use std::env::args;
use std::path::{Path, PathBuf};

use crate::engine::{Core, handoff};

/// Everything a shell's initialization script needs to know about the Git-Tool
/// installation it is being generated for.
pub struct ShellInit {
    /// The command used to start Git-Tool (as it was typed to run `shell-init`).
    pub app: String,
    /// The telemetry session shared by every command run from the shell.
    pub session_id: String,
    /// The private directory in which the `gt` function places its hand-off
    /// files (see [`handoff`]). When `None`, no such directory could be
    /// prepared and the shell must not be given a hand-off channel.
    pub handoff_dir: Option<PathBuf>,
}

impl ShellInit {
    /// Describes the running Git-Tool, preparing its hand-off directory.
    pub fn new(core: &Core) -> Self {
        Self {
            app: app_path(),
            session_id: core.analytics().session_id().to_string(),
            handoff_dir: handoff::prepare_directory(),
        }
    }

    /// The names Git-Tool is run by, each of which is offered completions:
    /// `gt`, `git-tool` and whatever the binary itself is called (with and
    /// without a Windows `.exe` extension).
    fn commands(&self) -> Vec<String> {
        let mut names = vec!["gt".to_string(), "git-tool".to_string()];

        if let Some(binary) = Path::new(&self.app).file_name().and_then(|n| n.to_str()) {
            let stem = match binary.len().checked_sub(4) {
                Some(end)
                    if binary.is_char_boundary(end)
                        && binary[end..].eq_ignore_ascii_case(".exe") =>
                {
                    &binary[..end]
                }
                _ => binary,
            };

            for name in [stem, binary] {
                if !name.is_empty() && !names.iter().any(|known| known == name) {
                    names.push(name.to_string());
                }
            }
        }

        names
    }

    /// The command names of [`Self::commands`], quoted for a shell and joined
    /// by `separator`.
    fn quoted_commands(&self, quote: fn(&str) -> String, separator: &str) -> String {
        self.commands()
            .iter()
            .map(|name| quote(name))
            .collect::<Vec<_>>()
            .join(separator)
    }
}

pub trait Shell {
    fn name(&self) -> &'static str;

    /// The line a user's shell profile evaluates. It only fetches the full
    /// script, so that an updated Git-Tool can change what the shell loads.
    fn short_init(&self) -> String;

    /// The full initialization script: completions, the telemetry session and
    /// the `gt` function, which lets Git-Tool change the shell's directory.
    fn long_init(&self, init: &ShellInit) -> String;

    fn config_file(&self) -> &'static str;
    fn install(&self) -> String;
}

pub fn get_shells() -> Vec<Box<dyn Shell>> {
    vec![
        Box::new(PowerShell),
        Box::new(Bash),
        Box::new(Zsh),
        Box::new(Fish),
    ]
}

fn app_path() -> String {
    args().next().unwrap_or_else(|| "git-tool".to_string())
}

/// Quotes a value for bash and zsh: everything within single quotes is literal,
/// and a single quote itself is written as `'\''`.
fn posix_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// Quotes a value for fish, where a backslash and a single quote are the only
/// characters which need escaping within single quotes.
fn fish_quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', r"\\").replace('\'', r"\'"))
}

/// Quotes a value for PowerShell, where a single quote within single quotes is
/// written twice.
fn powershell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// The `gt` function shared by bash and zsh.
///
/// The function names a file which does not exist yet and runs Git-Tool; when
/// Git-Tool wants the shell to move it creates that file with a `cd<TAB>path`
/// line in it, which the function applies and then removes. The line is only
/// ever handed to `cd` as data: it is never evaluated.
fn posix_wrapper(init: &ShellInit) -> String {
    let app = posix_quote(&init.app);

    // An alias would be expanded in place of the function, so it has to go.
    let Some(dir) = &init.handoff_dir else {
        return format!(
            r#"
unalias gt 2>/dev/null
gt() {{
    command {app} "$@"
}}
"#
        );
    };

    let dir = posix_quote(&dir.to_string_lossy());

    format!(
        r#"
unalias gt 2>/dev/null
gt() {{
    local handoff={dir}/$$.$RANDOM code verb arg
    GITTOOL_HANDOFF="$handoff" command {app} "$@"
    code=$?
    if [ -f "$handoff" ]; then
        while IFS=$'\t' read -r verb arg; do
            case "$verb" in
                cd) builtin cd -- "$arg" ;;
            esac
        done < "$handoff"
        command rm -f -- "$handoff"
    fi
    return $code
}}

export GITTOOL_WRAPPER=$$
"#
    )
}

/// PowerShell removes the first unquoted `--` from the arguments it gives a
/// function, which would turn `gt o -- make` into `gt o make`. This finds where
/// the `--` was written on the command line and, when it has gone missing,
/// leaves a corrected copy of the arguments in `$arguments` (`$null` otherwise,
/// since `@args` is the more faithful of the two when nothing was removed).
const POWERSHELL_ARGUMENTS: &str = r#"    $arguments = $null
    try {
        $name = $MyInvocation.InvocationName
        $column = $MyInvocation.OffsetInLine
        $ast = [System.Management.Automation.Language.Parser]::ParseInput($MyInvocation.Line, [ref]$null, [ref]$null)
        $call = $ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.CommandAst] -and $node.GetCommandName() -eq $name }, $true) |
            Where-Object { $_.Extent.StartColumnNumber -eq $column } |
            Select-Object -First 1
        if ($call) {
            $index = 0
            foreach ($element in @($call.CommandElements | Select-Object -Skip 1)) {
                if ($element.Extent.Text -eq '--') {
                    if ($index -ge $args.Count -or $args[$index] -ne '--') {
                        $restored = [System.Collections.ArrayList]@($args)
                        $restored.Insert($index, '--')
                        $arguments = $restored.ToArray()
                    }
                    break
                }
                # Elements which may not be exactly one argument end the search.
                if ($element -is [System.Management.Automation.Language.CommandParameterAst] -and $element.Argument) { break }
                if ($element -is [System.Management.Automation.Language.VariableExpressionAst] -and $element.Splatted) { break }
                $index++
            }
        }
    } catch {
        $arguments = $null
    }"#;

struct PowerShell;
impl Shell for PowerShell {
    fn name(&self) -> &'static str {
        "powershell"
    }

    fn short_init(&self) -> String {
        let app = app_path();
        format!(r#"Invoke-Expression (@(&"{app}" shell-init powershell --full) -join "`n")"#)
    }

    fn long_init(&self, init: &ShellInit) -> String {
        let app = &init.app;
        let quoted_app = powershell_quote(&init.app);
        let session_id = &init.session_id;

        // PowerShell looks a native command's completer up by the name it was
        // typed with, so each name is registered with and without `.exe`.
        let mut commands = init.commands();
        for name in init.commands() {
            let executable = format!("{name}.exe");
            if name != "gt"
                && !name.to_ascii_lowercase().ends_with(".exe")
                && !commands.contains(&executable)
            {
                commands.push(executable);
            }
        }
        let commands = commands
            .iter()
            .map(|name| powershell_quote(name))
            .collect::<Vec<_>>()
            .join(", ");

        // Aliases outrank functions in PowerShell, so an existing one has to go.
        let wrapper = match &init.handoff_dir {
            Some(dir) => format!(
                r#"
Remove-Item Alias:gt -Force -ErrorAction Ignore
function global:gt {{
{POWERSHELL_ARGUMENTS}
    $handoff = Join-Path {dir} "$PID.$([guid]::NewGuid().ToString('N'))"
    $code = 0
    try {{
        $env:GITTOOL_HANDOFF = $handoff
        if ($null -ne $arguments) {{ & {quoted_app} @arguments }} else {{ & {quoted_app} @args }}
        $code = $LASTEXITCODE
        if (Test-Path -LiteralPath $handoff) {{
            foreach ($line in Get-Content -LiteralPath $handoff -Encoding UTF8) {{
                $verb, $arg = $line -split "`t", 2
                if ($verb -eq 'cd') {{ Set-Location -LiteralPath $arg }}
            }}
        }}
    }} finally {{
        Remove-Item Env:GITTOOL_HANDOFF -ErrorAction Ignore
        Remove-Item -LiteralPath $handoff -ErrorAction Ignore
    }}
    $global:LASTEXITCODE = $code
}}

$env:GITTOOL_WRAPPER = "$PID"
"#,
                dir = powershell_quote(&dir.to_string_lossy())
            ),
            None => format!(
                r#"
Remove-Item Alias:gt -Force -ErrorAction Ignore
function global:gt {{
{POWERSHELL_ARGUMENTS}
    if ($null -ne $arguments) {{ & {quoted_app} @arguments }} else {{ & {quoted_app} @args }}
}}
"#
            ),
        };

        format!(
            r#"
Register-ArgumentCompleter -CommandName {commands} -ScriptBlock {{
param([string]$commandName, [string]$wordToComplete, [int]$cursorPosition)

&"{app}" complete --position $cursorPosition "$wordToComplete" | ForEach-Object {{
    [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
}}
}} -Native

$env:GITTOOL_SESSION_ID = "{session_id}"
{wrapper}"#
        )
    }

    fn config_file(&self) -> &'static str {
        "$PROFILE.CurrentUserAllHosts"
    }

    fn install(&self) -> String {
        let app = app_path();
        format!(r#"Invoke-Expression (&{app} shell-init powershell)"#)
    }
}

struct Bash;
impl Shell for Bash {
    fn name(&self) -> &'static str {
        "bash"
    }

    fn short_init(&self) -> String {
        let app = app_path();
        format!(
            r#"
if [ "${{BASH_VERSINFO[0]}}" -gt 4 ] || ([ "${{BASH_VERSINFO[0]}}" -eq 4 ] && [ "${{BASH_VERSINFO[1]}}" -ge 1 ])
then
source <("{app}" shell-init bash --full)
else
source /dev/stdin <<<"$("{app}" shell-init bash --full)"
fi
"#
        )
    }

    fn long_init(&self, init: &ShellInit) -> String {
        let app = posix_quote(&init.app);
        let commands = init.quoted_commands(posix_quote, " ");
        let session_id = &init.session_id;
        let wrapper = posix_wrapper(init);

        format!(
            r#"
_gittool_bash_autocomplete() {{
    local word=${{COMP_WORDS[COMP_CWORD]}}

    local completions
    completions="$({app} complete --position "${{COMP_POINT}}" "${{COMP_LINE}}" 2>/dev/null)"
    if [ $? -ne 0 ]; then
        completions=""
    fi

    COMPREPLY=( $(compgen -W "$completions" -- "$word") )
}}

complete -F _gittool_bash_autocomplete {commands}

export GITTOOL_SESSION_ID="{session_id}"
{wrapper}"#
        )
    }

    fn config_file(&self) -> &'static str {
        "~/.bashrc"
    }

    fn install(&self) -> String {
        let app = app_path();
        format!(r#"eval "$({app} shell-init bash)""#)
    }
}

struct Zsh;
impl Shell for Zsh {
    fn name(&self) -> &'static str {
        "zsh"
    }

    fn short_init(&self) -> String {
        let app = app_path();
        format!(r#"source <("{app}" shell-init zsh --full)"#)
    }

    fn long_init(&self, init: &ShellInit) -> String {
        let app = posix_quote(&init.app);
        let commands = init.quoted_commands(posix_quote, " ");
        let session_id = &init.session_id;
        let wrapper = posix_wrapper(init);

        format!(
            r#"
_gittool_zsh_autocomplete() {{
    local completions=("$({app} complete "$words")")

    reply=( "${{(ps:\n:)completions}}" )
}}

compctl -U -K _gittool_zsh_autocomplete {commands}

export GITTOOL_SESSION_ID="{session_id}"
{wrapper}"#
        )
    }

    fn config_file(&self) -> &'static str {
        "~/.zshrc"
    }

    fn install(&self) -> String {
        let app = app_path();
        format!(r#"eval "$({app} shell-init zsh)""#)
    }
}

struct Fish;
impl Shell for Fish {
    fn name(&self) -> &'static str {
        "fish"
    }

    fn short_init(&self) -> String {
        let app = app_path();
        format!(r#""{app}" shell-init fish --full | source"#)
    }

    fn long_init(&self, init: &ShellInit) -> String {
        let quoted_app = fish_quote(&init.app);
        let session_id = &init.session_id;

        // Defining the function replaces an existing `gt` alias, which fish
        // implements as a function of the same name. `cd` is fish's own wrapper
        // around the builtin, which keeps `cd -` and `prevd` working.
        let wrapper = match &init.handoff_dir {
            Some(dir) => format!(
                r#"
function gt --description 'Git-Tool'
    set -l handoff {dir}/$fish_pid.(random)
    env GITTOOL_HANDOFF=$handoff {quoted_app} $argv
    set -l code $status
    if test -f $handoff
        while read -l -d \t verb arg
            if test "$verb" = cd
                cd $arg
            end
        end < $handoff
        command rm -f -- $handoff
    end
    return $code
end

set -gx GITTOOL_WRAPPER $fish_pid
"#,
                dir = fish_quote(&dir.to_string_lossy())
            ),
            None => format!(
                r#"
function gt --description 'Git-Tool'
    command {quoted_app} $argv
end
"#
            ),
        };

        // The command as it was typed (often a full path) is registered too,
        // for fish versions which do not fall back to the binary's name.
        let mut commands = init.commands();
        if !commands.contains(&init.app) {
            commands.push(init.app.clone());
        }
        let completions: String = commands
            .iter()
            .map(|name| {
                format!(
                    "complete -f -c {} -a \"({quoted_app} complete (commandline -cp))\"\n",
                    fish_quote(name)
                )
            })
            .collect();

        format!(
            r#"set -gx GITTOOL_SESSION_ID "{session_id}"
{completions}{wrapper}"#
        )
    }

    fn config_file(&self) -> &'static str {
        "~/.config/fish/config.fish"
    }

    fn install(&self) -> String {
        let app = app_path();
        format!(r#"{app} shell-init fish | source"#)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn shell(name: &str) -> Box<dyn Shell> {
        get_shells()
            .into_iter()
            .find(|shell| shell.name() == name)
            .expect("a supported shell")
    }

    #[test]
    fn short_init_runs_the_full_init_through_the_app() {
        let app = app_path();

        for shell in get_shells() {
            let init = shell.short_init();
            let expected = format!("\"{app}\" shell-init {} --full", shell.name());

            for line in init.lines().filter(|line| line.contains("shell-init")) {
                assert!(
                    line.contains(&expected),
                    "the {} init script should run `{expected}`, got: {line}",
                    shell.name()
                );
            }
        }
    }

    #[test]
    fn fish_setup_uses_fish_syntax_and_config() {
        let fish = shell("fish");

        assert!(
            fish.config_file().ends_with("config.fish"),
            "fish reads its configuration from config.fish"
        );
        assert!(
            !fish.install().contains("$("),
            "command substitution with $() is not portable across fish versions"
        );
    }

    #[test]
    fn setup_does_not_install_an_alias() {
        for shell in get_shells() {
            assert!(
                !shell.install().to_lowercase().contains("alias"),
                "an alias for gt would stand in front of the {} function",
                shell.name()
            );
        }
    }

    #[rstest]
    #[case::bare_name("git-tool", &["gt", "git-tool"])]
    #[case::full_path("/usr/local/bin/git-tool", &["gt", "git-tool"])]
    #[case::renamed("/opt/tools/gittool", &["gt", "git-tool", "gittool"])]
    #[case::windows("git-tool.exe", &["gt", "git-tool", "git-tool.exe"])]
    fn completions_cover_every_name_for_the_binary(
        #[case] app: &str,
        #[case] expected: &[&str],
        #[values("powershell", "bash", "zsh", "fish")] name: &str,
    ) {
        let script = shell(name).long_init(&ShellInit {
            app: app.into(),
            session_id: "session".into(),
            handoff_dir: None,
        });

        let registrations: Vec<&str> = script
            .lines()
            .filter(|line| {
                ["complete -", "compctl ", "Register-ArgumentCompleter "]
                    .iter()
                    .any(|command| line.starts_with(command))
            })
            .collect();

        for command in expected {
            assert!(
                registrations.iter().any(|line| line
                    .split([' ', ','])
                    .any(|word| word.trim_matches('\'') == *command)),
                "{name} should offer completions for `{command}`, got: {registrations:?}"
            );
        }
    }

    #[rstest]
    #[case("powershell")]
    #[case("bash")]
    #[case("zsh")]
    #[case("fish")]
    fn no_hand_off_channel_without_a_private_directory(#[case] name: &str) {
        let script = shell(name).long_init(&ShellInit {
            app: "git-tool".into(),
            session_id: "session".into(),
            handoff_dir: None,
        });

        assert!(
            !script.contains("GITTOOL_HANDOFF") && !script.contains("GITTOOL_WRAPPER"),
            "the {name} function must not offer a channel it has no safe place for"
        );
    }

    /// Runs `script` in PowerShell after loading the initialization script
    /// generated for it, with a stand-in for the Git-Tool binary which asks for
    /// its first argument as the new directory (when one is given) and exits
    /// with its second. Returns what the script printed and the arguments the
    /// stand-in was last run with.
    fn run_in_powershell(
        program: &str,
        temp: &std::path::Path,
        script: &str,
    ) -> Option<(String, Vec<String>)> {
        let installed = std::process::Command::new(program)
            .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
            .output()
            .is_ok();
        if !installed {
            // GitHub's runners all ship PowerShell 7, so a skip there would
            // leave the function untested everywhere.
            assert!(
                program != "pwsh" || std::env::var_os("GITHUB_ACTIONS").is_none(),
                "pwsh should be installed on CI"
            );
            eprintln!("skipping: {program} is not installed");
            return None;
        }

        // A name which needs quoting, to prove that the script quotes it.
        let app = temp.join("git tool's stand-in.ps1");
        std::fs::write(
            &app,
            r#"[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'args.txt'), ($args -join "`n"))
if ($args[0] -and $env:GITTOOL_HANDOFF) { [IO.File]::WriteAllText($env:GITTOOL_HANDOFF, "cd`t$($args[0])`n") }
$code = 0
$null = [int]::TryParse("$($args[1])", [ref]$code)
exit $code
"#,
        )
        .unwrap();

        let handoff_dir = temp.join("hand off");
        std::fs::create_dir_all(&handoff_dir).unwrap();

        let init = shell("powershell").long_init(&ShellInit {
            app: app.to_string_lossy().into_owned(),
            session_id: "session".into(),
            handoff_dir: Some(handoff_dir),
        });

        let file = temp.join("session.ps1");
        std::fs::write(&file, format!("{init}\n{script}\nexit 0\n")).unwrap();

        let mut command = std::process::Command::new(program);
        command.args(["-NoProfile", "-NonInteractive"]);
        if cfg!(windows) {
            command.args(["-ExecutionPolicy", "Bypass"]);
        }
        let output = command
            .arg("-File")
            .arg(&file)
            .current_dir(temp)
            .env_remove("GITTOOL_HANDOFF")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let args = std::fs::read_to_string(temp.join("args.txt")).unwrap_or_default();

        Some((
            String::from_utf8_lossy(&output.stdout).into_owned(),
            args.lines().map(String::from).collect(),
        ))
    }

    #[rstest]
    #[case::plain("pwsh", "3", &["3"])]
    #[case::separator("pwsh", "3 -- --flag 'a b'", &["3", "--", "--flag", "a b"])]
    #[case::quoted_separator("pwsh", "3 '--' x", &["3", "--", "x"])]
    #[case::windows_powershell("powershell", "3 -- --flag 'a b'", &["3", "--", "--flag", "a b"])]
    fn powershell_function_moves_the_shell_and_cleans_up(
        #[case] program: &str,
        #[case] arguments: &str,
        #[case] received: &[&str],
    ) {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("a target with spaces");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("marker"), "").unwrap();

        let script = format!(
            "gt '{}' {arguments}\n\"code=$LASTEXITCODE\"\n\"moved=$(Test-Path -LiteralPath marker)\"\n\"left=$(@(Get-ChildItem -LiteralPath '{}').Count)\"",
            target.display(),
            temp.path().join("hand off").display()
        );

        let Some((output, args)) = run_in_powershell(program, temp.path(), &script) else {
            return;
        };
        let lines: Vec<&str> = output.lines().map(str::trim).collect();

        assert_eq!(
            lines,
            ["code=3", "moved=True", "left=0"],
            "{program} should keep the exit code, move to the target and remove the hand-off file"
        );
        assert_eq!(
            args[1..],
            *received,
            "{program} should pass every argument on, including the first `--`"
        );
    }

    #[rstest]
    #[case("pwsh")]
    #[case("powershell")]
    fn powershell_function_offers_completions(#[case] program: &str) {
        let temp = tempfile::tempdir().unwrap();

        let Some((_, args)) = run_in_powershell(
            program,
            temp.path(),
            "$null = TabExpansion2 -inputScript 'gt o ' -cursorColumn 5",
        ) else {
            return;
        };

        assert_eq!(
            args.first().map(String::as_str),
            Some("complete"),
            "{program} should ask Git-Tool to complete the arguments of `gt`"
        );
    }

    /// Runs `script` in a real shell after loading the initialization script
    /// generated for it, with a stand-in for the Git-Tool binary which asks for
    /// its first argument as the new directory (when one is given) and exits
    /// with its second. Returns what the script printed.
    #[cfg(unix)]
    fn run_in_shell(name: &str, temp: &std::path::Path, script: &str) -> Option<String> {
        use std::os::unix::fs::PermissionsExt;

        let installed = std::process::Command::new(name)
            .arg("-c")
            .arg("exit 0")
            .output()
            .is_ok();
        if !installed {
            eprintln!("skipping: {name} is not installed");
            return None;
        }

        // A name which needs quoting, to prove that the script quotes it.
        let app = temp.join("git tool's stand-in");
        std::fs::write(
            &app,
            "#!/bin/sh\nif [ -n \"$1\" ]; then printf 'cd\\t%s\\n' \"$1\" > \"$GITTOOL_HANDOFF\"; fi\nexit \"${2:-0}\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();

        let handoff_dir = temp.join("hand off");
        std::fs::create_dir_all(&handoff_dir).unwrap();
        std::fs::set_permissions(&handoff_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let init = shell(name).long_init(&ShellInit {
            app: app.to_string_lossy().into_owned(),
            session_id: "session".into(),
            handoff_dir: Some(handoff_dir),
        });

        let output = std::process::Command::new(name)
            .arg("-c")
            .arg(format!("{init}\n{script}"))
            .current_dir(temp)
            .env_remove("GITTOOL_HANDOFF")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{name} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    #[rstest]
    #[case("bash")]
    #[case("zsh")]
    #[case("fish")]
    #[cfg(unix)]
    fn function_moves_the_shell_and_cleans_up(#[case] name: &str) {
        let temp = tempfile::tempdir().unwrap();
        let temp_path = temp.path().canonicalize().unwrap();
        let target = temp_path.join("a target with spaces");
        std::fs::create_dir(&target).unwrap();

        let script = format!(
            "gt '{}' 3\necho \"code=$?\"\npwd\nls '{}' | wc -l",
            target.display(),
            temp_path.join("hand off").display()
        )
        // fish spells the exit status differently.
        .replace("$?", if name == "fish" { "$status" } else { "$?" });

        let Some(output) = run_in_shell(name, &temp_path, &script) else {
            return;
        };
        let lines: Vec<&str> = output.lines().map(str::trim).collect();

        assert_eq!(
            lines,
            ["code=3", &target.display().to_string(), "0"],
            "{name} should keep the exit code, move to the target and remove the hand-off file"
        );
    }

    #[rstest]
    #[case("bash")]
    #[case("zsh")]
    #[case("fish")]
    #[cfg(unix)]
    fn function_stays_put_without_a_directive(#[case] name: &str) {
        let temp = tempfile::tempdir().unwrap();
        let temp_path = temp.path().canonicalize().unwrap();

        let Some(output) = run_in_shell(name, &temp_path, "gt '' 0\npwd") else {
            return;
        };

        assert_eq!(output.trim(), temp_path.display().to_string());
    }
}
