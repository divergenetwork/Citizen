---
{
  "type": "tool",
  "name": "external-citizen-gateway",
  "description": "Where your own agent connects to its External Citizen agent: an MCP server at a public URL, with a key of its own.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Whom the gateway asks to connect an agent of their own. Required, and any\nother member is refused.",
    "type": "object",
    "properties": {
      "requests": {
        "description": "Who is asked, once, to connect an agent of their own. The request\nholds the MCP server's URL and its key, which let whoever has them\nact as this agent. With every list empty, nobody is asked.",
        "$ref": "#/$defs/Requests"
      }
    },
    "additionalProperties": false,
    "required": [
      "requests"
    ],
    "examples": [
      {
        "requests": {
          "accounts": {
            "identities": [
              {
                "issuer": "https://identity.diverge.network",
                "subject": "ronald.admin"
              }
            ],
            "tags": []
          },
          "agents": {
            "instances": [],
            "tags": []
          },
          "tools": {
            "instances": [],
            "tags": []
          }
        }
      }
    ],
    "$defs": {
      "Requests": {
        "description": "Who is asked. Every member is required.",
        "type": "object",
        "properties": {
          "accounts": {
            "description": "The accounts: people, and programs that act as one.",
            "$ref": "#/$defs/Accounts"
          },
          "agents": {
            "description": "The agents.",
            "$ref": "#/$defs/Agents"
          },
          "tools": {
            "description": "The tools.",
            "$ref": "#/$defs/Tools"
          }
        },
        "additionalProperties": false,
        "required": [
          "accounts",
          "agents",
          "tools"
        ]
      },
      "Accounts": {
        "description": "Some accounts. Both lists are required, and may be empty.",
        "type": "object",
        "properties": {
          "identities": {
            "description": "These accounts.",
            "type": "array",
            "items": {
              "$ref": "#/$defs/Peer"
            }
          },
          "tags": {
            "description": "The accounts that carry any one of these tags.",
            "type": "array",
            "items": {
              "type": "string"
            }
          }
        },
        "additionalProperties": false,
        "required": [
          "identities",
          "tags"
        ]
      },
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
      "Agents": {
        "description": "Some agents. Both lists are required, and may be empty.",
        "type": "object",
        "properties": {
          "instances": {
            "description": "These agents.",
            "type": "array",
            "items": {
              "$ref": "#/$defs/ExactAgent"
            }
          },
          "tags": {
            "description": "The agents that carry any one of these tags.",
            "type": "array",
            "items": {
              "type": "string"
            }
          }
        },
        "additionalProperties": false,
        "required": [
          "instances",
          "tags"
        ]
      },
      "ExactAgent": {
        "description": "One agent, by the template it was made from and its number among\nevery agent the civilization ever made from that template. The pair is\ngiven to nothing else ever, so one that is deleted is named by\nnothing after. No other member decodes.",
        "type": "object",
        "properties": {
          "template": {
            "description": "The template the agent was made from, by id.",
            "type": "string"
          },
          "index": {
            "description": "The agent's number among all agents the civilization ever made\nfrom that template.",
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
      "Tools": {
        "description": "Some tools. Both lists are required, and may be empty.",
        "type": "object",
        "properties": {
          "instances": {
            "description": "These tools.",
            "type": "array",
            "items": {
              "$ref": "#/$defs/Tool"
            }
          },
          "tags": {
            "description": "The tools that carry any one of these tags.",
            "type": "array",
            "items": {
              "type": "string"
            }
          }
        },
        "additionalProperties": false,
        "required": [
          "instances",
          "tags"
        ]
      },
      "Tool": {
        "description": "One tool.",
        "type": "object",
        "properties": {
          "template": {
            "description": "Its tool template, by id.",
            "type": "string"
          },
          "owner": {
            "description": "The agent whose own it is. Absent for a shared tool, which is no\none agent's.",
            "anyOf": [
              {
                "$ref": "#/$defs/ExactAgent"
              },
              {
                "type": "null"
              }
            ]
          }
        },
        "additionalProperties": false,
        "required": [
          "template"
        ]
      }
    }
  },
  "memory": 100663296,
  "disk": 268435456,
  "mode": "lazy",
  "scope": "instance",
  "api": true
}
---
# External Citizen gateway

Where your own agent connects to its External Citizen. Every External Citizen agent has a gateway of its
own, with a public URL and a key. How to set both up, connect your agent and use it is on the
[External Citizen](https://diverge.network/registry/diverge/external-citizen) agent's page: this one is
about the gateway's template.

## Setting it up

```json
{
  "image": {"digest": "sha256:<the digest of this image>",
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

- **`requests`**: who is asked, once, to connect an agent of their own. Every list is required:
  - `accounts`: `identities`, each an `issuer` and a `subject`; and `tags`, for every account that has one.
  - `agents`: `instances`, each `{"template": "<id>", "index": <n>}`; and `tags`.
  - `tools`: `instances`, each `{"template": "<id>"}`, with `"owner": {"template": "<id>", "index": <n>}` for
    one that is an agent's own; and `tags`.

  With every list empty nobody is asked, and you read the URL and the key yourself.
- **`expose`**: required, as it is above. `provider` is a connected provider that offers `expose`; the URL
  is there.

List the template's id in the External Citizen's template, in `tools` and in its `gateway` argument. Do not
give it to any other agent.

## Security

**Whoever has the URL and the key acts as the External Citizen agent.** The request for a connection
holds both, so these get them:

- **whoever `requests` names**: name only the person who will connect;
- **this template's authorizer**, which is shown the request it judges;
- **this tool's log**, which keeps the request. Let nobody read it whom you would not give the key.

An account allowed to use this tool's API can read the key too. No agent, tool or public caller can.

## Using it

Your agent adds the URL as an MCP server, sending `Authorization: Bearer <key>`. An account allowed to use
this tool's API reads them with a `GET`:

- `/api/url` answers `{"url":"…"}`;
- `/api/key` answers `{"key":"…"}`.

Until an agent has connected, the gateway makes one request of whoever `requests` names, holding both. The
first connection with the key withdraws it for good.

## What it is allowed to do

| Request | Of what | Why |
|---|---|---|
| `agents/connect` | its own agent | to use the agent's tools for yours |
| `agents/get` | its own agent | for its name |
| `tools/get` | itself | for its public URL |
| `requests/create` | whoever `requests` names | to ask for a connection |

- **`"admin"`** allows all of them. The gateway makes no others, whatever the agent connected to it does.
- **`"none"`** refuses all of them: your agent would have none of this agent's tools, and nobody would be
  asked.
- **An authorizer tool of your own** must allow `agents/connect`. Without `agents/get` the agent goes by its
  template and index; without the other two nobody is asked.

A refused request for a connection is not made again until the gateway next starts, and is in its log.

## What it keeps

The key, whether an agent has ever connected, and the messages your agent has not opened, until the
External Citizen agent is deleted.

## Source

<https://github.com/divergenetwork/Citizen>
