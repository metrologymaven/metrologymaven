# Connect an AI client

An AI client that speaks the Model Context Protocol (MCP) starts `fid mcp` itself and works in one project. You decide which one it is.

## 1. Create the project

[Your first project](first-project.md) says more about it:

```sh
fid project create-project --target root:projects/housing --label "Housing"
```

An agent that runs without a project can create one as well, with `project.create_project`, and the journal of the project names it. It can also allow a folder of this computer for `fid`, as you can; `fid settings list-folders` shows which folders there are and who added them. Neither you nor an agent can replace a project that is there. Which project an agent works in is fixed when the client starts `fid`: to have it work in a project that it has created, write that project into the entry below. The agent is told this line when it creates or opens a project. Its command `project.open_project` only checks another project and does not switch to it.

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

To let the client begin without a project, for example so that it creates the first one, use `"args": ["mcp", "--headless"]`. It then has the commands that need no project: those for the folders, and those that create, open and list projects. Without `--headless` and without a project, `fid mcp` looks for the app and ends if it does not run.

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
export FID_PROJECT=root:projects/housing
fid view list-proposals
fid view show-proposal --id <id>
```

`show-proposal` lists the commands of the agent with their parameters. Run those that you want in `main` yourself; what you do on the command line goes to `main`.

- **The names and texts in it are the agent's words.** Read them, and type them yourself instead of copying them into a terminal: a name can hold a quote and a command after it, or characters that you do not see.
- **New elements get other IDs.** If a later command of the agent names an element that an earlier one made, put in the ID that you got.

The proposal stays in the list as `open`, since this version cannot reject one either. The branch of the agent stays as it is.
