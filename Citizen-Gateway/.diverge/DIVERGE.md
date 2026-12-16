---
{
  "type": "tool",
  "name": "citizen-gateway",
  "description": "Where your own agent connects to its Citizen agent: an MCP server at a public URL, with a key of its own. Every Citizen agent has one.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "The gateway takes no arguments. A Citizen agent gives it `{}`.",
    "type": "object",
    "additionalProperties": false
  },
  "memory": 134217728,
  "disk": 268435456,
  "mode": "lazy",
  "scope": "instance",
  "api": true
}
---
# Citizen gateway

Where your own agent connects to its Citizen. Every Citizen agent has a gateway of its own, with a
public URL and a key; you never give it to an agent yourself. Everything about setting it up is on
the Citizen agent's page.

## Using it

You call two things, each with `tools api`, naming the gateway by its Citizen agent:

```bash
GATEWAY="$(diverge run agents get '{"agent":{"name":"<name>"}}' --jq '.found.dependencies[0]' | tr -d '"')"
TOOL="{\"template\":\"$GATEWAY\",\"owner\":{\"agent\":{\"name\":\"<name>\"}}}"
diverge run tools api "{\"tool\":$TOOL,\"method\":\"GET\",\"path\":\"/api/url\",\"headers\":[]}" </dev/null
diverge run tools api "{\"tool\":$TOOL,\"method\":\"GET\",\"path\":\"/api/key\",\"headers\":[]}" </dev/null
```

- `/api/url` prints `{"url":"…"}`: the MCP server your agent adds.
- `/api/key` prints `{"key":"…"}`: what your agent sends, as `Authorization: Bearer <key>`.

Only a person's account allowed to use the gateway's API gets either: no agent, tool or public
caller does. Anyone with the URL and the key acts as the Citizen agent.

## What it is allowed to do

It asks to use its own agent's tools as that agent, to read that agent's record, and to read its own
public URL. It reaches no other agent.

## What it keeps

The key, and the messages your agent has not opened, until the Citizen agent is deleted.

## Source

<https://github.com/divergenetwork/Citizen>
