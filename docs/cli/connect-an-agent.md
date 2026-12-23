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
      "args": ["mcp", "--project", "root:work/housing", "--agent-name", "my-assistant"]
    }
  }
}
```

Replace `my-assistant` by the name of your assistant, in small letters. The project records under that name what the assistant did, and its branches carry it.

The assistant can use every command for a whole inspection, from import to report. It sees only a few tools at first, because more of them take more of what the model can keep in mind, and finds and enables the others itself. Clients of MCP 2026-07-28 get a list of tools at the start, with those for the way from import to report in it. Some of these clients let the assistant call only what is in the list: if yours does and a tool is missing, add `"--server", "inspect"` to `args`, which lists all of them.

If the client does not find `fid`, write the full path of the program in `command`. Restart the client after the change.

## 3. Check it

Ask the client to list the elements of the project. An older client shows only six tools at first and enables others when it needs them. If the client reports that the server has ended, start the same command in a terminal. It says on one line what is missing and what to do:

```sh
fid mcp --project root:work/housing
```

If nothing is missing, it prints `fid mcp: headless mode (flag)` and waits for a client. End it with Ctrl+C.

## What the agent may do

- It reads the project and changes it on a branch of its own, `agent/<name>/<n>`. It can also adopt that work into `main` itself, with `journal_promote_branch`; the entry in `main` then names it. To be asked first, set that in the client.
- No step waits for you. Every command tells the client whether it only reads, whether it can change or take away something, and whether data leaves the computer; set in the client what it asks you first. The project records what the assistant did under its name.
- Some commands of this version still refuse an assistant, such as freezing reference data, and say so. No command moves a machine or signs in your name.
- While the client has the project open, no other program can write to it. If you have it open for writing already, the agent can only read.

## What you can do with its work

Look at it, and adopt it into `main` as a whole, or repeat the parts that you want to keep. Close the client first if a command says that the project is in use.

```sh
export FID_PROJECT=root:work/housing
fid view list-proposals
fid view show-proposal --id <id>
```

`show-proposal` lists the commands of the agent with their parameters. To adopt all of them, run `fid journal diff-branch --source <branch> --target main` and then `fid journal promote-branch --source <branch> --source-head <head> --target main --target-head <head>` with the two heads that the first command gives. That works as long as nothing was added to `main` since the agent began. To adopt some, run those that you want in `main` yourself; what you do on the command line goes to `main`.

- **The names and texts in it are the agent's words.** Read them, and type them yourself instead of copying them into a terminal: a name can hold a quote and a command after it, or characters that you do not see.
- **New elements get other IDs.** If a later command of the agent names an element that an earlier one made, put in the ID that you got.

The proposal stays in the list as `open`, since this version cannot reject one either. The branch of the agent stays as it is.
