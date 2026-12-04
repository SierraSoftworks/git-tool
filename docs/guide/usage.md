# Basic Usage
Git-Tool has a ton of useful commands, but you can probably get away with
knowing only three of them. Let's run through `gt open`, `gt new` and `gt scratch`
and show you how they work!

## Opening a Repo
So, you've just got Git-Tool installed and want to kick the tyres. The best place
to start is the same place you usually do, cloning a repo and opening it up.

```powershell
gt o gh:SierraSoftworks/git-tool
```

This will automatically clone the repo if it doesn't already exist on your
machine and then take your shell to it.

Anything you add after the repo is run inside it instead, leaving your shell
where it was. That can be one of the applications in your [config](../config/apps.md)
file, or any other command.

```powershell
# Open the repo in VS Code
gt o gh:SierraSoftworks/git-tool code

# Run a command in the repo
gt o gh:SierraSoftworks/git-tool git status
```

::: tip
Take a look at Git-Tool's config [registry](../config/registry.md) for a quick way
to add applications to your config.
:::

## Creating a new Repo
Okay, opening a repo is pretty easy - but how about creating a new one? Well,
Git-Tool takes care of all of that for you too. Let's try creating a quick test
repo to play around in.

```powershell
gt n --no-create-remote gh:YOURUSER/git-tool-example1
```

Once the repo has been created, Git-Tool takes your shell to it so that you
can get straight to work.

::: tip
We're using the [`--no-create-remote`](../commands/repos.md#new) option here to prevent Git-Tool from automatically
setting up a GitHub repo, but you can leave that out when creating real repositories.
You can also permanently disable this feature by disabling the 
[`create_remote`](../config/features.md#create-remote) feature flag.
:::

## Toying around
We just saw a great example of wanting to play around with something but not
really wanting to create repositories for it. That tends to happen quite a lot
and Git-Tool has just the command to help make it easier. Meet [Scratchpads](../commands/scratch.md),
the organized, weekly, folder where you can do exactly that.

To go to the current week's scratchpad, just run the following.

```powershell
# Go to the current week's scratchpad
gt s

# Go to a different week's scratchpad
gt s 2021w10
```

As with the `gt open` command, [`gt scratch`](../commands/scratch.md) lets you run
an application or command in the scratchpad if you would prefer.

```powershell
gt s code
```

## More
Of course, this is just the tip of the iceberg, take a look at the
[commands reference](../commands/README.md) to get an idea of everything Git-Tool can do.