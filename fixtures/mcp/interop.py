#!/usr/bin/env python3
"""The official Python MCP client against a built `fid mcp` (spec node AUTO.MCP.SESS, AC-10).

Run by hand, because it needs `pip install mcp` (2.4 or later):

    interop.py path/to/fid [arguments after `fid mcp`, by default --headless --server inspect]
"""
import asyncio
import sys

from mcp import Client, StdioServerParameters


async def main():
    server = StdioServerParameters(command=sys.argv[1], args=["mcp", *(sys.argv[2:] or ["--headless", "--server", "inspect"])])
    for mode in ("auto", "legacy"):
        async with Client(server, mode=mode) as client:
            tools = [t.name for t in (await client.list_tools()).tools]
            found = await client.call_tool("tools_search_tools", {"keyword": "project"})
            assert not found.is_error and found.structured_content["outcome"] == "computed"
            # The first call is answered by the server itself, this one by the bus.
            of_bus = {"command": "registry.list_commands@1", "args": {}}
            listed = await client.call_tool("tools_invoke_readonly", of_bus)
            assert not listed.is_error and listed.structured_content["outcome"] == "computed", listed
            print(f"{mode}: protocol {client.protocol_version}, {len(tools)} tools, two calls completed")


asyncio.run(main())
