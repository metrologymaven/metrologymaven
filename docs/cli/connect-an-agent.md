# Connect an AI client

An AI client that speaks the Model Context Protocol (MCP) starts `fid mcp` itself and works in one project. You create the project first, and you decide which one it is.

## 1. Create the project

Approve a folder and create a project in it, as [Your first project](first-project.md) shows in steps 1 and 2:

```sh
fid project create-project --target root:work/housing --label "Housing"
```

An agent cannot do either: it has no command that approves a folder, and none that creates a project. Which project it works in is fixed when the client starts `fid`. Its command `project.open_project` only checks another project and does not switch to it.

## 2. Tell the client how to start `fid`

Most clients have a settings file with a list of MCP servers. The name of the file and of the list differ; the entry usually looks like this:

```json
{
  "mcpServers": {
    "metrology-maven": {
      "command": "fid",
      "args": ["mcp", "--project", "root:work/housing"]
    }
  }
}
```

The client then offers the commands for projects, the journal, alignments and views, and those with which an agent attaches a summary to what it proposes. For a whole inspection, from import to report, with geometry, fits and results, add `"--server", "inspect"` to `args`. More tools take more of what the model can keep in mind, so begin without it.

If the client does not find `fid`, write the full path of the program in `command`. Restart the client after the change.

## 3. Check it

Ask the client to list the elements of the project. An older client shows only six tools at first and enables others when it needs them. If the client reports that the server has ended, start the same command in a terminal. It says on one line what is missing and what to do:

```sh
fid mcp --project root:work/housing
```

If nothing is missing, it prints `fid mcp: headless mode (flag)` and waits for a client. End it with Ctrl+C.

## What the agent may do

- It reads the project and changes it on a branch of its own, `agent/<name>/<n>`. Your branch `main` stays as it is until you adopt a change.
- Releases, sending data out and commands to devices are never run for it. It can only file a request that you decide.
- While the client has the project open, no other program can write to it. If you have it open for writing already, the agent can only read.
