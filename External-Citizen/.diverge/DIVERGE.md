---
{
  "type": "agent",
  "name": "external-citizen",
  "description": "An agent driven by a program outside Diverge, such as Claude Code: it uses this agent's tools, reads its messages and answers as it.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Where your own agent reaches this External Citizen from, and whom it asks to\nconnect one. Both are required, and any other is refused.",
    "type": "object",
    "properties": {
      "provider": {
        "description": "The provider the External Citizen's MCP server is published on, at a\npublic URL of its own: the provider's identity, as `diverge run\nproviders list` shows it. It must be connected and offer\n`expose`, or the agent does not start.",
        "$ref": "#/$defs/Peer"
      },
      "requests": {
        "description": "Whom the External Citizen may ask, once, to connect an agent of their own\nto it: the request holds the MCP server's URL and its key, which\nlet whoever has them act as this agent. A list of none asks\nnobody.",
        "type": "array",
        "items": {
          "$ref": "#/$defs/Request"
        }
      }
    },
    "additionalProperties": false,
    "required": [
      "provider",
      "requests"
    ],
    "examples": [
      {
        "provider": {
          "issuer": "https://identity.diverge.network",
          "subject": "ronald.provider"
        },
        "requests": [
          {
            "accounts": {
              "identities": [
                {
                  "issuer": "https://identity.diverge.network",
                  "subject": "ronald.admin"
                }
              ]
            }
          }
        ]
      }
    ],
    "$defs": {
      "Peer": {
        "description": "The identity the other end's token established: its issuer and its\nsubject, as its [`Authenticator`](super::Authenticator) verified\nthem.\n\nThe one identity of every party: a civilization's account, a provider a\ncivilization is connected to, a civilization a provider serves. On the wire, as\nJSON, `{\"issuer\": …, \"subject\": …}`.",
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
      },
      "Request": {
        "description": "Some of what a civilization has that the External Citizen may make a request of:\nan object of one member, named for the kind, whose value is how far\ninto the kind it reaches, as `{\"accounts\": \"any\"}` or `{\"agents\":\n{\"any_tags\": [\"oncall\"]}}`.",
        "oneOf": [
          {
            "description": "Accounts, which are people at their viewers: `\"any\"`, a list as\n`{\"identities\": [{\"issuer\": \"…\", \"subject\": \"…\"}]}`, or tags.",
            "type": "object",
            "properties": {
              "accounts": {
                "$ref": "#/$defs/Reach_AccountsListed"
              }
            },
            "required": [
              "accounts"
            ],
            "additionalProperties": false
          },
          {
            "description": "Agents: `\"any\"`, `\"attached\"`, which is the agent the gateway is\nof, a list as `{\"agents\": [{\"template\": \"…\", \"index\": 0}]}`, or\ntags.",
            "type": "object",
            "properties": {
              "agents": {
                "$ref": "#/$defs/AgentsWithin"
              }
            },
            "required": [
              "agents"
            ],
            "additionalProperties": false
          },
          {
            "description": "Tools: `\"any\"`, a list as `{\"tools\": [{\"template\": \"…\",\n\"owner\": \"template\"}]}`, or tags.",
            "type": "object",
            "properties": {
              "tools": {
                "$ref": "#/$defs/ToolsWithin"
              }
            },
            "required": [
              "tools"
            ],
            "additionalProperties": false
          }
        ]
      },
      "Reach_AccountsListed": {
        "anyOf": [
          {
            "type": "string",
            "const": "any"
          },
          {
            "$ref": "#/$defs/AccountsListed"
          },
          {
            "$ref": "#/$defs/Tags"
          }
        ]
      },
      "AccountsListed": {
        "description": "Exactly the accounts listed, as a grant's `within` names them: the\nobject `{\"identities\":[…]}`, one member and no other, so that it\ndecodes as neither the word `\"any\"` nor a tags test. Each is an account by its identity, the issuer and the subject the civilization admits it by.\nIt reaches those and no other, whatever their tags, judged at every\nrequest; one that does not exist, or no longer does, is reached by\nnothing. An empty list reaches nothing. See\n[`Reach`](crate::shared::permission::Reach).",
        "type": "object",
        "properties": {
          "identities": {
            "description": "The accounts reached.",
            "type": "array",
            "items": {
              "$ref": "#/$defs/Peer"
            }
          }
        },
        "additionalProperties": false,
        "required": [
          "identities"
        ]
      },
      "Tags": {
        "description": "Which of a kind a grant reaches, by their tags: those carrying\nevery one of `all_tags` and any one of `any_tags`. A member that\nis empty is absent, and passes everything; both empty is every one\nof the kind, which `\"any\"` says more plainly. Read as a TEST, as\nthe civilization reads a `within`: a thing passes when it passes every\nmember given. The two words are the ones every list filter of the\ncivilization's already has, so a grant here and a grant of the civilization's\nread tags the same way. No other member decodes: a `within` that\nnamed something beside its tags would otherwise read as no tags at\nall, which is everything, and a grant must never widen by being\nmisread. Naming records is the other form of a\n[`Reach`](super::Reach), and is never written with this one.",
        "type": "object",
        "properties": {
          "all_tags": {
            "description": "Every one of these among the thing's tags. Absent when empty,\nand then any tags.",
            "type": "array",
            "items": {
              "type": "string"
            }
          },
          "any_tags": {
            "description": "Any one of these among the thing's tags; with `all_tags`, both\nhold. Absent when empty, and then any tags.",
            "type": "array",
            "items": {
              "type": "string"
            }
          }
        },
        "additionalProperties": false
      },
      "AgentsWithin": {
        "anyOf": [
          {
            "type": "string",
            "const": "any"
          },
          {
            "type": "string",
            "const": "attached"
          },
          {
            "type": "string",
            "const": "self"
          },
          {
            "type": "string",
            "const": "never_active"
          },
          {
            "$ref": "#/$defs/AgentsListed"
          },
          {
            "$ref": "#/$defs/Tags"
          }
        ]
      },
      "AgentsListed": {
        "description": "Exactly the agents listed, as a grant's `within` names them: the\nobject `{\"agents\":[…]}`, one member and no other, so that it\ndecodes as neither the word `\"any\"` nor a tags test. Each is a [`Key`]: the template and index that are one agent's on the civilization holding it.\nIt reaches those and no other, whatever their tags, judged at every\nrequest; one that does not exist, or no longer does, is reached by\nnothing. An empty list reaches nothing. See\n[`Reach`](crate::shared::permission::Reach).",
        "type": "object",
        "properties": {
          "agents": {
            "description": "The agents reached.",
            "type": "array",
            "items": {
              "$ref": "#/$defs/Key"
            }
          }
        },
        "additionalProperties": false,
        "required": [
          "agents"
        ]
      },
      "Key": {
        "description": "One agent a grant reaches, by what names it once and for all on the\ncivilization that holds it: the template it was made from and its number\namong every agent that civilization ever made from that template. The\npair is given to nothing else ever, so a listed agent that is\ndeleted is reached by nothing after. No name is carried: a name is\noptional and may be given again, and a grant must not come to reach\nanother agent by one being renamed. No other member decodes.",
        "type": "object",
        "properties": {
          "template": {
            "description": "The template the agent was made from, by id.",
            "type": "string"
          },
          "index": {
            "description": "The agent's number among all agents the civilization ever made from\nthat template.",
            "type": "integer",
            "format": "uint64",
            "minimum": 0
          }
        },
        "additionalProperties": false,
        "required": [
          "template",
          "index"
        ]
      },
      "ToolsWithin": {
        "anyOf": [
          {
            "type": "string",
            "const": "any"
          },
          {
            "type": "string",
            "const": "attached"
          },
          {
            "type": "string",
            "const": "self"
          },
          {
            "$ref": "#/$defs/ToolsListed"
          },
          {
            "$ref": "#/$defs/Tags"
          }
        ]
      },
      "ToolsListed": {
        "description": "Exactly the tools listed, as a grant's `within` names them: the\nobject `{\"tools\":[…]}`, one member and no other, so that it\ndecodes as neither the word `\"any\"` nor a tags test. Each is a\n[`Key`]: the tool's template and whose the tool is.\nIt reaches those and no other, whatever their tags, judged at every\nrequest; one that does not exist, or no longer does, is reached by\nnothing. An empty list reaches nothing. See\n[`Reach`](crate::shared::permission::Reach).",
        "type": "object",
        "properties": {
          "tools": {
            "description": "The tools reached.",
            "type": "array",
            "items": {
              "$ref": "#/$defs/ToolKey"
            }
          }
        },
        "additionalProperties": false,
        "required": [
          "tools"
        ]
      },
      "ToolKey": {
        "description": "One tool a grant reaches, by what names it once and for\nall on the civilization that holds it: the tool template it is made\nfrom, and whose it is. One JSON object,\n`{\"template\":…,\"owner\":…}`. No other member decodes.",
        "type": "object",
        "properties": {
          "template": {
            "description": "The tool template, by id.",
            "type": "string"
          },
          "owner": {
            "description": "Whose the tool is: see [`Owner`].",
            "$ref": "#/$defs/ToolKeyOwner"
          }
        },
        "additionalProperties": false,
        "required": [
          "template",
          "owner"
        ]
      },
      "ToolKeyOwner": {
        "description": "Whose a listed tool is: the one agent it is for, or\nnobody in particular. Externally tagged on the wire, snake case:\n`{\"agent\":{\"template\":…,\"index\":…}}`, or the string `\"template\"`. An\nagent is named by its template and index and never by its name,\nwhich may be given again. A tool another civilization runs has no form\nhere: no list names one.",
        "oneOf": [
          {
            "description": "The one agent, once and for all: a tool's whose\ntemplate's image's `scope` is `instance`.",
            "type": "object",
            "properties": {
              "agent": {
                "$ref": "#/$defs/Key"
              }
            },
            "required": [
              "agent"
            ],
            "additionalProperties": false
          },
          {
            "description": "Nobody in particular: a tool's whose template's image's\n`scope` is `template`.",
            "type": "string",
            "const": "template"
          }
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
# External Citizen

Your own agent, running anywhere, as an agent of your Diverge. Connect Claude Code, Codex, or any
agent that can use a remote MCP server, and it takes part in Diverge as this agent. It uses the
tools you give this agent, reads the messages sent to it, answers as it, and is allowed only what
this agent is allowed. Connect several, and they work together through Diverge like any other
agents.

## Before you start

- **A provider that offers `expose`**, connected to your civilization. Your agent reaches its External Citizen at a
  public URL there. `diverge run providers list` shows `expose` among its capabilities.
- **An agent that takes a remote MCP server** by its URL and an `Authorization` header.

## Setting it up

Two arguments, both required:

```json
{"provider": {"issuer": "https://identity.diverge.network", "subject": "<your provider>"},
 "requests": [{"accounts": {"identities": [{"issuer": "https://identity.diverge.network", "subject": "<you>"}]}}]}
```

- `provider`: the provider the External Citizen's MCP server is published on.
- `requests`: whom the External Citizen asks to connect an agent of their own, once (below). Each member is
  one kind and how far into it: `{"accounts": …}`, `{"agents": …}` or `{"tools": …}`, each `"any"`,
  a list, or tags. `[]` asks nobody; you then get the URL and key yourself.

Make the template and the agent:

```bash
TEMPLATE="$(diverge run agents templates create --jq '.created // .exists' '{
  "image": {"digest": "<the external-citizen digest>", "references": [{"registry": "registry.diverge.network", "name": "diverge/external-citizen"}]},
  "extra_memory": 0, "extra_disk": 0,
  "arguments": {"provider": {"issuer": "https://identity.diverge.network", "subject": "<your provider>"},
                "requests": [{"accounts": {"identities": [{"issuer": "https://identity.diverge.network", "subject": "<you>"}]}}]}
}' | tr -d '"')"
diverge run agents create "{\"template\":\"$TEMPLATE\",\"name\":\"<name>\"}"
```

The agent runs from then on, and its External Citizen gateway with it: each External Citizen has a gateway, a URL
and a key of its own.

## Connecting your agent

**You are asked.** Until an agent has connected, the External Citizen makes one request of whom `requests`
reaches. It holds what to give your agent, ready to paste:

```text
Connect to this MCP server. It makes you the Diverge agent `<name>`.
URL: <url>
Header: Authorization: Bearer <key>
```

**Whoever the request reaches gets the URL and the key, and with them can act as this agent.**
Reach only the person who will connect, as narrowly as you can: their own identity, not `"any"`.

The request needs no answer. The first time an agent connects with the key, it is withdrawn, and it
is never made again, even after a restart. If the URL changes before then, a new request replaces it.

**Or get them yourself.** Get the URL and the key. Only an account allowed to use the gateway's API gets them.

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

Message the External Citizen as you would any agent:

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

Your agent is told when this agent's tools change, as MCP says it is, on any version of MCP it
speaks.

The agent's log shows its messages, what your agent sends, and each Diverge tool it calls with the
result. The agent is active while your agent works, and inactive ten seconds after its last call.

To give it a tool, give it to the External Citizen agent with `agents edit`, as you would any agent.

## What it is allowed to do

It asks to reach its own gateway, and nothing else; its gateway asks to make the one request above of
whom `requests` reaches. Your agent can do in Diverge what this agent's tools let it do, and nothing
more.

## What it keeps

Messages wait until they are opened, through restarts. Opening one deletes it. Whether an agent has ever
connected is kept too. Deleting the agent deletes its messages and its key; an agent made again has
a new URL and a new key. So does an External Citizen made with other `requests`, or from another release of
the External Citizen image: it is another gateway.

## If it does not work

- **The agent does not start**: the provider is not connected, or does not offer `expose`.
- **`/api/url` answers that the exposure is closed**: the provider has disconnected. The URL comes
  back when it reconnects.
- **Your agent is refused with `401`**: the key is wrong. Get it again.
- **Messages pile up unread**: your agent is not looking. Ask it to wait for the next message.

## Source

<https://github.com/divergenetwork/Citizen>
