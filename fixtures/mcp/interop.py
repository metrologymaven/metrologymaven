#!/usr/bin/env python3
"""The official Python MCP client against a built `fid mcp` (spec node AUTO.MCP.SESS, AC-10).

Run by hand, because it needs `pip install mcp` (2.4 or later), an approved folder and a project in it:

    interop.py client-settings.json

The file is the example of docs/cli/connect-an-agent.md. It writes to the project, on branches of the agent.
"""
import asyncio
import json
import os
import re
import subprocess
import sys

from mcp import Client, MCPError, StdioServerParameters

# Commands that the product has and that no agent is offered.
HIDDEN = ["project.create_project", "decide.set_default_rule", "journal.promote_protected_branch"]
ENABLED = ["project.list_elements@1", "project.create_group@1", "geo.create_point_set@1", "align.adopt_alignment@1"]


async def outcome(client, tool, arguments):
    result = await client.call_tool(tool, arguments)
    told = " ".join(getattr(c, "text", "") for c in result.content)
    return result.structured_content["outcome"], told, result.structured_content


async def session(server, mode, commands):
    async with Client(server, mode=mode) as client:
        before = {t.name for t in (await client.list_tools()).tools}
        assert ("project_create_group" in before) == (mode != "legacy") and (mode != "legacy" or len(before) == 6), before
        enabled, told, _ = await outcome(client, "tools_enable_tools", {"commands": ENABLED})
        assert enabled == ("computed" if mode == "legacy" else "failed"), told
        assert "project_create_group" in {t.name for t in (await client.list_tools()).tools}

        # The bus runs a write, names what is missing, and files a request for what only a person decides.
        assert (await outcome(client, "project_create_group", {"name": mode}))[0] == "committed"
        missing = await outcome(client, "project_create_group", {})
        assert missing[0] == "failed" and "`name`" in missing[1], missing
        adoption = {"alignment": "t", "expected_digest": "sha256:" + "0" * 64}
        assert (await outcome(client, "align_adopt_alignment", adoption))[0] == "request_filed"
        # A tool that is hidden and one that does not exist get the same words.
        assert set(HIDDEN) <= commands, set(HIDDEN) - commands
        refusals = []
        for tool in [*(c.replace(".", "_") for c in HIDDEN), "no_such_tool"]:
            try:
                await client.call_tool(tool, {})
                raise AssertionError(tool)
            except MCPError as e:
                refusals.append(str(e).replace(tool, "<tool>"))
        assert len(set(refusals)) == 1 and "tools_search_tools" in refusals[0], refusals

        # One call runs and one waits behind it; both are cancelled. The first commits all the same, and the client
        # is told of that once. The second never runs.
        async def count():
            _, told, content = await outcome(client, "project_list_elements", {})
            return len(content["result"]["elements"]), told.count("that you cancelled had already begun")

        points = [[float(i % 97), float(i // 97), 0.0] for i in range(10000)]
        there, _ = await count()
        calls = [asyncio.create_task(client.call_tool("geo_create_point_set", {"name": n, "points": points})) for n in "ab"]
        # The server reads in order and answers this one itself, so it has both calls when the answer is there.
        await asyncio.sleep(0)
        assert (await outcome(client, "tools_search_tools", {"keyword": "point"}))[0] == "computed"
        assert not any(call.done() for call in calls), "the first call was too short to be cancelled"
        for call in calls:
            call.cancel()
        ended = await asyncio.gather(*calls, return_exceptions=True)
        assert all(isinstance(e, asyncio.CancelledError) for e in ended), ended
        assert await count() == (there + 1, 1)
        assert await count() == (there + 1, 0)
        print(f"{mode}: protocol {client.protocol_version}, {len(before)} tools at first, all steps as expected")


async def main():
    with open(sys.argv[1], encoding="utf-8") as f:
        entry = next(iter(json.load(f)["mcpServers"].values()))
    args = entry["args"] + ["--server", "inspect"]
    listed = subprocess.run([entry["command"], "registry", "list-commands", "--json"], capture_output=True, check=True)
    commands = set(re.findall(r'"([a-z_]+\.[a-z_0-9]+)(?:@\d+)?"', listed.stdout.decode()))
    server = StdioServerParameters(command=entry["command"], args=args, env=dict(os.environ))
    for mode in ("auto", "legacy"):
        await session(server, mode, commands)


asyncio.run(main())
