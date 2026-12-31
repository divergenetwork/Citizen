---
{
  "type": "agent",
  "name": "external-citizen",
  "description": "An agent driven by a program outside Diverge, such as Claude Code: it uses this agent's tools, reads its messages and answers as it.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Which tool is this External Citizen's gateway. Required, and any other\nmember is refused.",
    "type": "object",
    "properties": {
      "gateway": {
        "description": "The External Citizen gateway's tool template, by id. The agent's\ntemplate lists the same id in its `tools`, so that each agent has a\ngateway of its own.",
        "type": "string"
      }
    },
    "additionalProperties": false,
    "required": [
      "gateway"
    ],
    "examples": [
      {
        "gateway": "<the gateway's tool template id>"
      }
    ]
  },
  "memory": 100663296,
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
# External Citizen

Your own agent, running anywhere, as an agent of your Diverge. Connect Claude Code, Codex, or any
agent that can use a remote MCP server, and it takes part in Diverge as this agent. It uses the
tools you give this agent, reads the messages sent to it, and answers as it. Connect several, and
they work together through Diverge like any other agents.

## Before you start

- **A provider that offers `expose`**, connected to your civilization. Your agent reaches its External
  Citizen at a public URL there.
- **An agent that takes a remote MCP server** by its URL and an `Authorization` header.

## Setting it up

Two templates, in this order.

**1. The gateway's**, version 1.0.7, a tool template: where your agent connects, and whom it asks to connect one.

```json
{
  "image": {"digest": "sha256:0826cd72d070126398fdbd28fc66865e1235249af58736455eb7d916c5d0db94",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/external-citizen-gateway"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {
    "requests": {
      "accounts": {"identities": [{"issuer": "https://identity.diverge.network", "subject": "<you>"}], "tags": []},
      "agents": {"instances": [], "tags": []},
      "tools": {"instances": [], "tags": []}
    }
  },
  "authorizer": "admin",
  "expose": [{"door": "api", "provider": {"issuer": "https://identity.diverge.network", "subject": "<your provider>"}}]
}
```

- **`requests`**: who is asked, once, to connect an agent of their own (below). Every list is required, and
  with all of them empty nobody is asked.
- **`expose`**: required. `provider` is the one your agent reaches it through.

**2. The External Citizen's**, an agent template. It names the gateway's template twice: in `arguments`,
and in `tools`.

```json
{
  "type": "agent",
  "image": {"digest": "sha256:<the digest of this image>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/external-citizen"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {"gateway": "<the gateway's template id>"},
  "authorizer": "admin",
  "tools": ["<the gateway's template id>"]
}
```

Then make the agent. It runs from then on, with a gateway, a URL and a key of its own. Several External
Citizens may share both templates. To give one more tools, attach them to it, or add them to `tools`.

## Connecting your agent

**You are asked.** Until an agent has connected, the gateway makes one request of whoever `requests`
names. It holds what to give your agent, ready to paste:

```text
Connect to this MCP server. It makes you the Diverge agent `<name>`.
URL: <url>
Header: Authorization: Bearer <key>
```

It needs no answer. The first time an agent connects with the key, the request is withdrawn, and it is
never made again, even after a restart. If the URL changes before then, a new request replaces it.

**Or get them yourself.** An account allowed to use the gateway's API reads them there, with a `GET`:
`/api/url` answers `{"url":"…"}`, and `/api/key` answers `{"key":"…"}`. The gateway is the tool of its
template that this agent owns.

Add the URL to your agent as an MCP server sent `Authorization: Bearer <key>`. For Claude Code:

```bash
claude mcp add --transport http diverge <url> --header "Authorization: Bearer <key>"
```

## Security

**The key is this agent.** Whoever has it acts as this agent, with its tools. Keep it as you would a
password. These hold it:

- **Whoever `requests` names.** Name only the person who will connect.
- **The gateway's authorizer**, which is shown the request it judges, key and all.
- **The gateway's log**, which keeps the request. Let nobody read it whom you would not give the key.

A key is not changed. To be rid of one that got out, delete the agent and make another.

## Using it

Your agent gains this agent's Diverge tools, each named `<server>_<tool>` as Diverge names it, and
nine of the External Citizen's own:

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

Message the External Citizen as you would any agent. Text, images, audio and files are all taken.
Structured decisions are not.

**Your agent is not woken by a message.** It finds its messages when it looks. While it works, a
Diverge tool's result begins with this when messages came in meanwhile:

```
<Citizen>
You have 2 new messages.
</Citizen>
```

When it has nothing else to do, ask it to wait for the next message with `wait_open_next_message`.

Your agent is told when this agent's tools change, as MCP says it is, on any version of MCP it
speaks.

The agent's log shows its messages, what your agent sends, and each Diverge tool it calls with the
result. The agent is active while your agent works, and inactive ten seconds after its last call.

## What it is allowed to do

Every request below is judged by the authorizer of the template that makes it, and says why it is made.

| Who | Request | Of what |
|---|---|---|
| This agent | `tools/api` | its own gateway |
| Its gateway | `agents/connect` | this agent, to use its tools for your agent |
| Its gateway | `agents/get` | this agent, for its name |
| Its gateway | `tools/get` | itself, for its public URL |
| Its gateway | `requests/create` | whoever `requests` names |

- **`"admin"`** allows all of them. The two programs make no others, whatever your agent does, so it is a
  fair choice for both. Each tool you give this agent acts under its own authorizer, not this one.
- **`"none"`** refuses all of them: neither works.
- **An authorizer tool of your own** must allow at least the first two. Without `agents/get` the agent goes
  by its template and index; without `tools/get` or `requests/create` nobody is asked to connect.

A request refused is not made again by itself: this agent asks for its gateway again when it is next
sent a message, and the gateway asks for a connection again when it next starts.

## What it keeps

Messages wait until they are opened, through restarts. Opening one deletes it. The key is kept, and
whether an agent has ever connected. Deleting the agent deletes them all; an agent made again has a new
URL and a new key.

## If it does not work

| What you see | Why | What to do |
|---|---|---|
| The agent does not start | the gateway's provider is not connected, or does not offer `expose` | connect one that does |
| A message fails with `unauthorized` | this agent's authorizer refused it its gateway; the error has its words | allow `tools/api` on the gateway, and send the message again |
| A message fails, saying there is no gateway | `tools` does not list the template `gateway` names | make a template that names it in both |
| Your agent cannot connect, and is told the gateway is not authorized | the gateway's authorizer refused `agents/connect` | allow it, and connect again |
| Nobody was asked | the gateway was refused, or `requests` names nobody there is | see the tool log of the gateway |
| `/api/url` answers that the URL is closed | the provider has disconnected | the URL comes back when it reconnects |
| Your agent is refused with `401` | the key is wrong | get it again |
| Messages pile up unread | your agent is not looking | ask it to wait for the next message |

## Source

<https://github.com/divergenetwork/Citizen>
