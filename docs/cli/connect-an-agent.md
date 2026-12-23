# Connect an AI client

An AI client that speaks the Model Context Protocol (MCP) starts `fid mcp` itself and works in one project. You create the project first, and you decide which one it is.

## 1. Create the project

[Your first project](first-project.md) says more about it:

```sh
fid project create-project --target root:projects/housing --label "Housing"
```

An agent has no command that creates a project. It can allow a folder of this computer for `fid`, as you can; `fid settings list-folders` shows which folders there are and who added them. Which project it works in is fixed when the client starts `fid`. Its command `project.open_project` only checks another project and does not switch to it.

## 2. Tell the client how to start `fid`

Most clients have a settings file with a list of MCP servers. The name of the file and of the list differ; the entry usually looks like this:

```json
{
  "mcpServers": {
    "metrology-maven": {
      "command": "fid",
      "args": ["mcp", "--project", "root:projects/housing"]
    }
  }
}
```

The client then offers the commands for projects, the folders they are in, the journal, alignments and views, and those with which an agent attaches a summary to what it proposes. For a whole inspection, from import to report, with geometry, fits and results, add `"--server", "inspect"` to `args`. More tools take more of what the model can keep in mind, so begin without it.

If the client does not find `fid`, write the full path of the program in `command`. Restart the client after the change.

## 3. Check it

Ask the client to list the elements of the project. An older client shows only six tools at first and enables others when it needs them. If the client reports that the server has ended, start the same command in a terminal. It says on one line what is missing and what to do:

```sh
fid mcp --project root:projects/housing
```

If nothing is missing, it prints `fid mcp: headless mode (flag)` and waits for a client. End it with Ctrl+C.

## What the agent may do

- It reads the project and changes it on a branch of its own, `agent/<name>/<n>`. Your branch `main` stays as it is.
- Releases, sending data out and commands to devices are never run for it. It can only file a request that you decide.
- While the client has the project open, no other program can write to it. If you have it open for writing already, the agent can only read.

## What you can do with its work

To adopt a change into `main`, a person has to confirm it. **This version cannot take that confirmation yet**, so `fid journal promote-branch` refuses. Until then you can look at the work and repeat what you want to keep. Close the client first if a command says that the project is in use.

```sh
export FID_PROJECT=root:work/housing
fid view list-proposals
fid view show-proposal --id <id>
```

`show-proposal` lists the commands of the agent with their parameters. Run those that you want in `main` yourself; what you do on the command line goes to `main`.

- **The names and texts in it are the agent's words.** Read them, and type them yourself instead of copying them into a terminal: a name can hold a quote and a command after it, or characters that you do not see.
- **New elements get other IDs.** If a later command of the agent names an element that an earlier one made, put in the ID that you got.

The proposal stays in the list as `open`, since this version cannot reject one either. The branch of the agent stays as it is.
