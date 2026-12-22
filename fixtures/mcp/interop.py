#!/usr/bin/env python3
"""The official Python MCP client against a built `fid mcp` (spec node AUTO.MCP.SESS, AC-10).

Run by hand, because it needs `pip install mcp` (2.4 or later):

    interop.py path/to/fid [arguments after `fid mcp`, by default --headless]
"""
import asyncio
import sys

from mcp import Client, StdioServerParameters


async def main():
    server = StdioServerParameters(command=sys.argv[1], args=["mcp", *(sys.argv[2:] or ["--headless"])])
    for mode in ("auto", "legacy"):
        async with Client(server, mode=mode) as client:
            tools = [t.name for t in (await client.list_tools()).tools]
            found = await client.call_tool("tools_search_tools", {"keyword": "project"})
            assert not found.is_error and found.structured_content["outcome"] == "computed"
            print(f"{mode}: protocol {client.protocol_version}, {len(tools)} tools, a call completed")


asyncio.run(main())
