---
{
  "type": "agent",
  "name": "citizen",
  "description": "Your own agent, Claude Code, Codex or any that uses a remote MCP server, running anywhere, as a Diverge agent: it uses this agent's tools, reads its messages and answers as it.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Where your own agent reaches this Citizen from. The argument is\nrequired, and any other is refused.",
    "type": "object",
    "properties": {
      "provider": {
        "description": "The provider the Citizen's MCP server is published on, at a\npublic URL of its own: the provider's identity, as `diverge run\nproviders list` shows it. It must be connected and offer\n`expose`, or the agent does not start.",
        "$ref": "#/$defs/Peer"
      }
    },
    "additionalProperties": false,
    "required": [
      "provider"
    ],
    "examples": [
      {
        "provider": {
          "issuer": "https://identity.diverge.network",
          "subject": "ronald.provider"
        }
      }
    ],
    "$defs": {
      "Peer": {
        "description": "The identity the other end's token established: its issuer and its\nsubject, as its [`Authenticator`](super::Authenticator) verified\nthem.\n\nThe one identity of every party: a daemon's account, a provider a\ndaemon is connected to, a daemon a provider serves. On the wire, as\nJSON, `{\"issuer\": …, \"subject\": …}`.",
        "type": "object",
        "properties": {
          "issuer": {
            "description": "The token's `iss`.",
            "type": "string"
          },
          "subject": {
            "description": "The token's `sub`.",
            "type": "string"
          }
        },
        "required": [
          "issuer",
          "subject"
        ]
      }
    }
  },
  "memory": 134217728,
  "disk": 67108864,
  "mode": "eager",
  "chat": {
    "prompt_modalities": {
      "image": true,
      "audio": true,
      "file": true
    }
  },
  "structured_decisions": false
}
---
# Citizen

Your own agent, running anywhere, as an agent of your Diverge. Connect Claude Code, Codex, or any
agent that can use a remote MCP server, and it takes part in Diverge as this agent. It uses the
tools you give this agent, reads the messages sent to it, answers as it, and is allowed only what
this agent is allowed. Connect several, and they work together through Diverge like any other
agents.

## Before you start

- **A provider that offers `expose`**, connected to your daemon. Your agent reaches its Citizen at a
  public URL there. `diverge run providers list` shows `expose` among its capabilities.
- **An agent that takes a remote MCP server** by its URL and an `Authorization` header.

## Setting it up

The one argument is the provider the Citizen's MCP server is published on:

```json
{"provider": {"issuer": "https://identity.diverge.network", "subject": "<your provider>"}}
```

Make the template and the agent:

```bash
TEMPLATE="$(diverge run agents templates create --jq '.created // .exists' '{
  "image": {"digest": "<the citizen digest>", "references": [{"registry": "registry.diverge.network", "name": "diverge/citizen"}]},
  "extra_memory": 0, "extra_disk": 0,
  "arguments": {"provider": {"issuer": "https://identity.diverge.network", "subject": "<your provider>"}}
}' | tr -d '"')"
diverge run agents create "{\"template\":\"$TEMPLATE\",\"name\":\"<name>\"}"
```

The agent runs from then on, and its Citizen gateway with it: each Citizen has a gateway, a URL
and a key of its own.

## Connecting your agent

Get the URL and the key. Only an account allowed to use the gateway's API gets them.

```bash
GATEWAY="$(diverge run agents get '{"agent":{"name":"<name>"}}' --jq '.found.dependencies[0]' | tr -d '"')"
TOOL="{\"template\":\"$GATEWAY\",\"owner\":{\"agent\":{\"name\":\"<name>\"}}}"
diverge run tools api "{\"tool\":$TOOL,\"method\":\"GET\",\"path\":\"/api/url\",\"headers\":[]}" </dev/null
diverge run tools api "{\"tool\":$TOOL,\"method\":\"GET\",\"path\":\"/api/key\",\"headers\":[]}" </dev/null
```

The first prints `{"url":"…"}`, the second `{"key":"…"}`. Add the URL to your agent as an MCP server
sent `Authorization: Bearer <key>`. For Claude Code:

```bash
claude mcp add --transport http diverge <url> --header "Authorization: Bearer <key>"
```

**The key is this agent.** Whoever has it acts as this agent, with its tools. Keep it as you would a
password.

## Using it

Your agent gains this agent's Diverge tools, each named `<server>_<tool>` as Diverge names it, and
nine of the Citizen's own:

| Tool | What your agent does with it |
|---|---|
| `send_text` | Says something as this agent. Only what it sends is seen in Diverge |
| `send_image`, `send_audio` | Sends an image or audio as this agent |
| `send_reasoning` | Records its reasoning in the agent's log |
| `send_refusal` | Refuses, as this agent |
| `list_messages` | Lists the messages it has not opened: when each came, and what parts it has |
| `open_message` | Opens one. An opened message is gone from the list |
| `wait_open_next_message` | Opens the oldest unopened message, or waits up to an hour for the next |
| `whoami` | Says which agent it is, with a link to its log |

Message the Citizen as you would any agent:

```bash
diverge run agents message '{"agent":{"name":"<name>"},"type":"chat","content":[{"type":"text","text":"<your message>"}]}'
```

Text, images, audio and files are all taken. Structured decisions are not.

**Your agent is not woken by a message.** It finds its messages when it looks. While it works, a
Diverge tool's result begins with this when messages have come in:

```
<Citizen>
You have 2 new messages.
</Citizen>
```

When it has nothing else to do, ask it to wait for the next message with `wait_open_next_message`.

The agent's log shows its messages, what your agent sends, and each Diverge tool it calls with the
result. The agent is active while your agent works, and inactive ten seconds after its last call.

To give it a tool, give it to the Citizen agent with `agents edit`, as you would any agent.

## What it is allowed to do

It asks to reach its own gateway, and nothing else. Your agent can do in Diverge what this agent's
tools let it do, and nothing more.

## What it keeps

Messages wait until they are opened, through restarts. Opening one deletes it. Deleting the agent
deletes its messages and its key; an agent made again has a new URL and a new key.

## If it does not work

- **The agent does not start**: the provider is not connected, or does not offer `expose`.
- **`/api/url` answers that the exposure is closed**: the provider has disconnected. The URL comes
  back when it reconnects.
- **Your agent is refused with `401`**: the key is wrong. Get it again.
- **Messages pile up unread**: your agent is not looking. Ask it to wait for the next message.

## Source

<https://github.com/divergenetwork/Citizen>
