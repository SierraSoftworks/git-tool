# Setup

## update <Badge text="v1.4+"/>

We like to think that we're pretty good at updating Git-Tool to ensure that it
is using the latest stable libraries and includes all the best features. Of
course, that also means some pretty regular releases (usually once every week or
two) and for a command line application, that can mean that things get outdated
pretty quickly.

To help with that, we added the `gt update` command which will automatically
download the latest version of Git-Tool for your operating system (if we support
it in our release builds).

::: warning We use an [three-phase update strategy][update-strategy] for
Git-Tool and, as a result, we can't update it if other instances are currently
running. **To make sure the update completes successfully, close down all
running instances of Git-Tool (including shells it has launched) before
updating.** :::

#### Example

```powershell
# Update to the latest available release for your OS
gt update

# Update to a specific release version
gt update v2.2.0
```

## shell-init <Badge text="v1.5+"/>

The `gt shell-init` command prints the script which integrates Git-Tool with your shell. You
load it from your shell's profile, which means that it is regenerated whenever you update
Git-Tool. The script sets up:

 - **The `gt` function** <Badge text="v4.0+"/>, which runs `git-tool` and then moves your shell
   to the repository, worktree or scratchpad you asked for.
 - **Autocompletion** for both `gt` and `git-tool`.
 - **A marker** which lets Git-Tool tell you when the integration is loaded but something (like
   an old `alias gt=git-tool`) is bypassing it.

::: tip
Take a look at the [shell setup guide](../guide/installation.md#setting-up-your-shell) for
detailed instructions, and run [`gt doctor`](#doctor) to check that the integration is active.
:::

::: details How does the `gt` function move my shell?
A program cannot change the directory of the shell which started it, so the `gt` function passes
`git-tool` the name of a file (in the `GITTOOL_HANDOFF` environment variable) which does not exist
yet, inside a directory only you can access. When a command wants to move your shell, Git-Tool
creates that file and writes a `cd<TAB><path>` line to it; the function reads the file once
`git-tool` exits, changes directory, and deletes it.

If you maintain your own wrapper (for a shell we don't support yet), implementing this is all you
need to do. When `GITTOOL_HANDOFF` isn't set, Git-Tool launches your default app in the target
directory instead, as it did in v3.
:::

#### Example

::: code-tabs

@tab PowerShell

```powershell
# $PROFILE.CurrentUserAllHosts
Invoke-Expression (&git-tool shell-init powershell)
```

@tab bash

```bash
# ~/.bashrc
eval "$(git-tool shell-init bash)"
```

@tab zsh

```bash
# ~/.zshrc
eval "$(git-tool shell-init zsh)"
```

@tab fish

```bash
# ~/.config/fish/config.fish
git-tool shell-init fish | source
```

:::

## doctor

The `gt doctor` command checks that your environment is set up correctly for Git-Tool and tells
you how to fix anything which isn't.

 - **Config** which development and scratchpad directories are in use, and whether Git-Tool
   can access them.
 - **Shell integration** <Badge text="v4.0+"/> whether the `gt` function is active in the
   shell you ran it from, or is being bypassed by an old `alias gt`.
 - **Services** whether Git-Tool can reach your hosting services, and whether telemetry is on.

#### Example

```powershell
gt doctor
```

## complete <Badge text="v1.2+"/> <Badge text="internal" type="warning"/>

The `gt complete` command is part of the internal autocomplete plumbing used by
Git-Tool. It is a flagrant copy of the
[dotnet CLI autocomplete](https://docs.microsoft.com/en-us/dotnet/core/tools/enable-tab-autocomplete)
interface and accepts a combination of the current command input and the
position of the cursor (if provided) to generate suggestions.

::: warning This command is part of Git-Tool's internal API and may change
without notice and without a major version bump. Please avoid depending on its
semantics and instead use `gt shell-init` to configure your environment. :::

#### Options

- `--position` allows a shell which supports this parameter to provide
  information about the current cursor position to improve autocomplete
  suggestion quality.

#### Example

```powershell
gt complete "gt o git-too"
```

[update-strategy]: https://blog.sierrasoftworks.com/2019/10/15/app-updates/
