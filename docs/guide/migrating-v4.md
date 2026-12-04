---
description: How to migrate from Git-Tool v3.x to v4.x quickly and easily.
---

# Migrating to v4.x

Git-Tool v4.x changes what happens when you open something. Instead of starting a
new shell inside your repository (and leaving you to `exit` your way back out of
a stack of them), `gt o my-repo` now moves the shell you are already in. Commands
are still run for you when you ask for them: `gt o my-repo code`.

Most people only need to make one change: [update your shell profile](#your-shell-profile).

## Your shell profile

The `gt` command is now a shell function, since only your shell can change its
own directory.

 - **Remove your alias.** Delete the `alias gt=git-tool` (or `New-Alias -Name gt ...`)
   line from your profile, it would bypass the new function.
 - **Keep the `shell-init` line.** It now defines `gt` as well as setting up
   autocompletion. See the [shell setup guide](installation.md#setting-up-your-shell).
 - **Check your work.** Start a new terminal and run [`gt doctor`](../commands/setup.md#doctor),
   which reports whether the integration is active.

```diff
 # ~/.bashrc
-alias gt="git-tool"
 eval "$(git-tool shell-init bash)"
```

::: tip
Shells without the integration (and scripts calling `git-tool` directly) keep the
v3 behaviour: your default app is launched inside the repository.
:::

## Your commands

The target now comes first, and whatever follows it is the command to run there.

 - **Target, then command.** `gt o code my-repo` becomes `gt o my-repo code`, and
   the command no longer has to be an app from your config: `gt o my-repo git status`.
 - **Current directory.** When the first thing you pass is exactly the name of one
   of your apps, it runs wherever you are (`gt o code`). Use `--` for any other
   command (`gt o -- git status`).
 - **Options first.** Flags and `KEY=VALUE` overrides go before the command they
   apply to, as everything after it is passed along untouched:
   `gt w --rm feat/x cargo test` and `gt o my-repo FOO=bar make`.

| v3.x | v4.x |
| ---- | ---- |
| `gt o my-repo` (new shell) | `gt o my-repo` (same shell) |
| `gt o code my-repo` | `gt o my-repo code` |
| `gt o my-repo make FOO=bar` | `gt o my-repo FOO=bar make` |
| `gt s code 2024w01` | `gt s 2024w01 code` |
| `gt w feat/x --rm` | `gt w --rm feat/x <command>` |
| `gt n -o gh:me/new-repo` | `gt n gh:me/new-repo` |
| `exit` (to get back to your repo from a worktree) | `gt ..` |

## Your config

Your existing config file continues to work without changes.

 - **`open_new_repo_in_default_app`** has been removed, [`gt new`](../commands/repos.md#new)
   always takes you to the repository it creates. The flag is ignored if present.
 - **`telemetry`** is only ever enabled by you. If your config already enables it,
   Git-Tool tells you so once; turn it off with `gt config feature telemetry false`.
 - **`check_for_updates`** now runs in the background at most once a day, so it
   no longer needs a long-lived shell to tell you about new releases.

## New in v4.x

 - **[`gt /` and `gt ..`](../commands/repos.md)** take you to the root of the
   worktree, scratchpad or repository you are in, and to the repository a worktree
   belongs to.
 - **`--path`** on [`gt info`](../commands/repos.md#info) and
   [`gt worktree`](../commands/dev.md#worktree) prints a directory for use in your
   own scripts, without creating anything.
 - **`gt w --rm`** removes the worktree you are in and takes you back to the
   repository; **`gt temp --keep`** takes you to a temporary directory which is
   yours to keep.
