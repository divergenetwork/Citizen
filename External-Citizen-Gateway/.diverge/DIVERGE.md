---
{
  "type": "tool",
  "name": "external-citizen-gateway",
  "description": "Where your own agent connects to its External Citizen agent: an MCP server at a public URL, with a key of its own.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Whom the gateway may ask to connect an agent of their own. An External Citizen\nagent gives it its own `requests`.",
    "type": "object",
    "properties": {
      "requests": {
        "description": "Whom the gateway may ask, once, to connect an agent of their own\nto it: the request holds the MCP server's URL and its key, which\nlet whoever has them act as this agent. A list of none asks\nnobody.",
        "type": "array",
        "items": {
          "$ref": "#/$defs/Request"
        }
      }
    },
    "additionalProperties": false,
    "required": [
      "requests"
    ],
    "examples": [
      {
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
      "Request": {
        "description": "Some of what a civilization has that the gateway may make a request of:\nan object of one member, named for the kind, whose value is how far\ninto the kind it reaches, as `{\"accounts\": \"any\"}` or `{\"agents\":\n{\"any_tags\": [\"oncall\"]}}`.",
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
  "disk": 268435456,
  "mode": "lazy",
  "scope": "instance",
  "api": true
}
---
# External Citizen gateway

Where your own agent connects to its External Citizen. Every External Citizen agent has a gateway of its own, with a
public URL and a key; you never give it to an agent yourself. Everything about setting it up is on
the External Citizen agent's page. Its one argument, `requests`, is the External Citizen's own, passed on.

## Using it

You call two things, each with `tools api`, naming the gateway by its External Citizen agent:

```bash
GATEWAY="$(diverge run agents get '{"agent":{"name":"<name>"}}' --jq '.found.dependencies[0]' | tr -d '"')"
TOOL="{\"template\":\"$GATEWAY\",\"owner\":{\"agent\":{\"name\":\"<name>\"}}}"
diverge run tools api "{\"tool\":$TOOL,\"method\":\"GET\",\"path\":\"/api/url\",\"headers\":[]}" </dev/null
diverge run tools api "{\"tool\":$TOOL,\"method\":\"GET\",\"path\":\"/api/key\",\"headers\":[]}" </dev/null
```

- `/api/url` prints `{"url":"…"}`: the MCP server your agent adds.
- `/api/key` prints `{"key":"…"}`: what your agent sends, as `Authorization: Bearer <key>`.

Only a person's account allowed to use the gateway's API gets either: no agent, tool or public
caller does. Anyone with the URL and the key acts as the External Citizen agent.

**It also hands them out, once.** Until an agent has connected, it makes one request of whom
`requests` reaches, holding the URL and the key to paste into an agent. **Whoever it reaches can act
as the External Citizen agent.** The first connection with the key withdraws it for good.

The agent's tools' notifications reach your agent on every MCP version it speaks: list changes on a
`subscriptions/listen` stream or its session, and a call's progress on that call.

## What it is allowed to do

It asks to use its own agent's tools as that agent, to read that agent's record, to read its own
public URL, and to make requests of whom `requests` reaches. It reaches no other agent.

## What it keeps

The key, whether an agent has ever connected, and the messages your agent has not opened, until the
External Citizen agent is deleted.

## Source

<https://github.com/divergenetwork/Citizen>
