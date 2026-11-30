use std::env::args;

use crate::engine::Core;

pub trait Shell {
    fn name(&self) -> &'static str;
    fn short_init(&self) -> String;
    fn long_init(&self, core: &Core) -> String;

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

struct PowerShell;
impl Shell for PowerShell {
    fn name(&self) -> &'static str {
        "powershell"
    }

    fn short_init(&self) -> String {
        let app = app_path();
        format!(r#"Invoke-Expression (@(&"{app}" shell-init powershell --full) -join "`n")"#)
    }

    fn long_init(&self, core: &Core) -> String {
        let app = app_path();
        let session_id = core.analytics().session_id();

        format!(
            r#"
Register-ArgumentCompleter -CommandName gt, git-tool, git-tool.exe -ScriptBlock {{
param([string]$commandName, [string]$wordToComplete, [int]$cursorPosition)

&"{app}" complete --position $cursorPosition "$wordToComplete" | ForEach-Object {{
    [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
}}
}} -Native

# `gt` runs Git-Tool and then moves into any directory it asked for (via the
# file named by GITTOOL_CD_FILE), since Git-Tool can't change our location itself.
Remove-Item -Path Alias:gt -Force -ErrorAction SilentlyContinue
function global:gt {{
    $cdFile = [System.IO.Path]::GetTempFileName()
    $previous = $env:GITTOOL_CD_FILE
    $env:GITTOOL_CD_FILE = $cdFile
    try {{
        & "{app}" @args
        $code = $LASTEXITCODE
    }} finally {{
        $env:GITTOOL_CD_FILE = $previous
    }}

    $target = Get-Content -LiteralPath $cdFile -Raw -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $cdFile -Force -ErrorAction SilentlyContinue
    if ($target) {{
        Set-Location -LiteralPath $target.Trim()
    }}

    $global:LASTEXITCODE = $code
}}

$env:GITTOOL_SESSION_ID = "{session_id}"
"#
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

    fn long_init(&self, core: &Core) -> String {
        let app = app_path();
        let session_id = core.analytics().session_id();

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

complete -F _gittool_bash_autocomplete gt git-tool

{wrapper}
export GITTOOL_SESSION_ID="{session_id}"
"#,
            wrapper = posix_wrapper(&app)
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

    fn long_init(&self, core: &Core) -> String {
        let app = app_path();
        let session_id = core.analytics().session_id();

        format!(
            r#"
_gittool_zsh_autocomplete() {{
    local completions=("$({app} complete "$words")")

    reply=( "${{(ps:\n:)completions}}" )
}}
    
compctl -U -K _gittool_zsh_autocomplete git-tool gt

{wrapper}
export GITTOOL_SESSION_ID="{session_id}"
"#,
            wrapper = posix_wrapper(&app)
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

    fn long_init(&self, core: &Core) -> String {
        let app = app_path();
        let session_id = core.analytics().session_id();

        format!(
            r#"set -gx GITTOOL_SESSION_ID "{session_id}"
complete -f -c {app} -a "({app} complete (commandline -cp))"

# `gt` runs Git-Tool and then moves into any directory it asked for (via the
# file named by GITTOOL_CD_FILE), since Git-Tool can't change our directory itself.
function gt --wraps "{app}" --description "Git-Tool, able to change your shell's directory"
    set -l cd_file (mktemp)
    or begin
        command "{app}" $argv
        return
    end

    env GITTOOL_CD_FILE=$cd_file "{app}" $argv
    set -l code $status

    if test -s $cd_file
        cd (cat $cd_file)
        or set code $status
    end
    command rm -f $cd_file
    return $code
end"#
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

/// The `gt` wrapper used by POSIX-like shells (bash and zsh). Git-Tool can't
/// change the directory of the shell which started it, so it writes the
/// directory it wants us to move to into the file named by `GITTOOL_CD_FILE`
/// and this function changes into it once Git-Tool exits.
fn posix_wrapper(app: &str) -> String {
    format!(
        r#"# `gt` runs Git-Tool and then moves into any directory it asked for (via the
# file named by GITTOOL_CD_FILE), since Git-Tool can't change our directory itself.
unalias gt 2>/dev/null
gt() {{
    local cd_file code
    cd_file="$(mktemp "${{TMPDIR:-/tmp}}/gittool-cd.XXXXXX")" || {{
        command "{app}" "$@"
        return
    }}

    GITTOOL_CD_FILE="$cd_file" command "{app}" "$@"
    code=$?

    if [ -s "$cd_file" ]; then
        cd -- "$(cat "$cd_file")" || code=$?
    fi
    rm -f -- "$cd_file"
    return $code
}}
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_installs_a_directory_changing_gt_function() {
        let core = Core::builder().with_default_config().build();

        for shell in get_shells() {
            let init = shell.long_init(&core);
            assert!(
                init.contains("GITTOOL_CD_FILE"),
                "the {} init script should hand Git-Tool a directory change file",
                shell.name()
            );
            assert!(
                !shell.install().contains("alias gt"),
                "the {} install snippet must not alias `gt`, as an alias would shadow the wrapper function",
                shell.name()
            );
        }
    }
}
