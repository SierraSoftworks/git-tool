# Scratchpads
Scratchpads are Git-Tools version of dumping all of your "unsorted" work onto your
desktop because you can't be bothered to figure out a better place to put them. Well,
almost the same, except that it keeps the chaos neatly organized by week so you can
impress co-workers with your mad organization skills. Don't worry, we won't tell them
if you don't.

#### Directory Structure
The naming scheme used to generate scratchpads is `YEAR-WEEK`, so you'll end up with
directories like `2021w10` for the 10th week of 2021. This works well when it comes
to maintaining context for your current week, with the idea that you probably don't
care too much about things left in your scratchpads from 6 months ago. Of course,
if you decide you want to promote something to a proper project, you can always
use [`gt new`](repos.md#new) to give it its own repository.

<FileTree>

 - scratch
   - 2020w48
   - 2021w10
   - 2021w11
</FileTree>


## scratch <Badge text="v1.2.8+"/>
The `gt scratch` command opens a weekly scratchpad for you to work in. It's a great
place for you to toss things you're hacking on, notes you're taking or just to have
somewhere relatively organized to play around with a new toy.

It works just like the [`gt open`](repos.md#open) command, it just doesn't use git: `gt s` takes
your shell to the scratchpad <Badge text="v4.0+"/>, and anything you add after its name is run
there as a command instead. Have fun :smile:.

#### Aliases
 - `gt scratch`
 - `gt s`


#### Example
```powershell
# Go to the current week's scratchpad
gt s

# Go to a specific week's scratchpad
gt s 2021w10

# Open the current week's scratchpad in VS Code
gt s code

# Go to a specially named scratchpad folder
gt s 2021w10-super-important

# Run a command in a scratchpad
gt s 2021w10 ls -la

# Run a command in the current week's scratchpad
gt s -- ls -la
```

::: tip
You don't need to use our naming scheme if you don't want to, just run `gt s something` and
we'll create a `something` folder for you with no complaints. *This can be useful if you
have an important project which you don't want to lose track of.*
:::

## temp <Badge text="v3.6.0+" />
The `gt temp` command creates a temporary folder, runs a command in it and deletes the folder
again once the command exits. This is useful when you want to quickly test something without
leaving a mess behind.

::: tip
The command can be one of your apps or any other program (`gt temp git clone <url> .`). If you
don't provide one, your default app (the first one in your config) is launched.
:::

#### Aliases
 - `gt temp`
 - `gt tmp`
 - `gt t` <Badge text="removed in v3.11" type="danger" />

#### Example
```powershell
# Open a temporary scratchpad in your default app
gt tmp

# Open a temporary scratchpad in PowerShell
gt temp pwsh

# Create a temporary scratchpad, go to it, and don't delete it afterwards
gt temp --keep
```

::: warning
Applications which exit immediately after launching (like VSCode's `code` command) will cause
the temporary folder to be deleted immediately after the application is launched. You can prevent
this by using the `--keep` flag to prevent the folder from being deleted - however you will need
to manually clean it up when you're done (in this case it works much the same as a standard scratchpad).
:::
