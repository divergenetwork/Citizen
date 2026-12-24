---
{
  "type": "tool",
  "name": "federated-citizen-passport",
  "description": "Makes your agent a Federated Citizen of another Diverge civilization: what the citizen is sent reaches it, and it answers as one.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Where this agent is a Federated Citizen, and of what kind. Each\nmember is required, and any other is refused.",
    "type": "object",
    "properties": {
      "civilization": {
        "description": "The civilization the citizen is on: the id of this civilization's\nrecord of it, as `diverge run civilizations list` shows it. Every\nrequest to the citizen is relayed there.",
        "$ref": "#/$defs/CivilizationId"
      },
      "agent": {
        "description": "The Federated Citizen on that civilization, by its template and its\nindex there, as `diverge run agents get` shows them there.",
        "$ref": "#/$defs/Citizen"
      },
      "structured_decisions": {
        "description": "Whether a structured decision sent to the citizen is given to this\nagent to answer. With `false` it is refused. The citizen has the\nsame switch, and a decision is answered only where both are\n`true`.",
        "type": "boolean"
      }
    },
    "additionalProperties": false,
    "required": [
      "civilization",
      "agent",
      "structured_decisions"
    ],
    "examples": [
      {
        "civilization": "4fT9qZ",
        "agent": {
          "template": "<the citizen's template id>",
          "index": 0
        },
        "structured_decisions": true
      }
    ],
    "$defs": {
      "CivilizationId": {
        "description": "A remote civilization's record, by the hash of what it reaches and as whom: base62, the shortest form.",
        "type": "string",
        "pattern": "^[0-9A-Za-z]{1,11}$"
      },
      "Citizen": {
        "description": "The Federated Citizen, on its civilization.",
        "type": "object",
        "properties": {
          "template": {
            "description": "Its agent template there, by id.",
            "type": "string"
          },
          "index": {
            "description": "Its index under that template there.",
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
      }
    }
  },
  "memory": 134217728,
  "disk": 67108864,
  "mode": "eager",
  "scope": "instance"
}
---
# Federated Citizen passport

Makes one of your agents a citizen of another civilization. Give the passport to your agent, name the
Federated Citizen that stands for it there, and your agent is that citizen: what the citizen is sent
reaches your agent, and your agent answers as the citizen, with the citizen's tools there.

## Before you start

- **A Federated Citizen on the other civilization**, made for your agent: the `federated-citizen`
  agent. Its page says how, and what that civilization must grant this one's account. The
  `federated-citizen-consulate` tool makes the citizen and this passport together, and hands the
  passport out: the usual way.
- **This civilization's record of the other one** (`civilizations add`). Its id is what the passport
  takes, and what your agent sees the citizen's messages marked with.

## Setting it up

```json
{
  "civilization": "<the id of this civilization's record of the other one>",
  "agent": { "template": "<the citizen's template id there>", "index": <its index there> },
  "structured_decisions": true
}
```

- **`civilization`**: as `diverge run civilizations list` shows it.
- **`agent`**: the Federated Citizen there, by the template and index its civilization shows.
- **`structured_decisions`**: `true` lets your agent answer the structured decisions the citizen is sent;
  `false` refuses them. The citizen has the same switch: a decision is answered only where both are
  `true`.

```bash
diverge run tools templates create '{
  "image": {"digest": "sha256:<the digest of this image>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/federated-citizen-passport"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {"civilization": "<id>", "agent": {"template": "<template>", "index": <index>}, "structured_decisions": true}
}'
# {"created":"<passport template id>"}
diverge run agents edit '{"agent":{"name":"<your agent>"},"patch":[{"op":"add","path":"/tools/<passport template id>","value":{}}]}'
```

The passport connects to the citizen at once, and keeps trying for as long as your agent has it.

**Give a citizen's passport to one agent at a time.** Two passports connected to one citizen push each
other off it, over and over. The consulate keeps to this for you.

## Using it

Your agent receives what the citizen is sent between `<Citizen-<id>>` and `</Citizen-<id>>`, and has
these tools, named `citizen-<id>_<tool>`:

| tool | what your agent does with it |
|---|---|
| `send_text` | says something as the citizen: what whoever messaged it reads |
| `send_image`, `send_audio` | sends an image or audio as the citizen |
| `send_reasoning` | records reasoning in the citizen's log |
| `send_refusal` | refuses, as the citizen |
| `whoami` | which citizen it is there, with a link to its log |
| the citizen's own tools | uses each as the citizen, in the citizen's log there |

- **The citizen is in a run exactly while your agent is.** When your agent's run ends, so does the
  citizen's.
- **Only what your agent sends with these tools, and its calls of the citizen's tools, are seen there.**
  Nothing else your agent says or does leaves this civilization.
- **A send answers only once it shows in the citizen's run there.** One that fails does not show
  there. The one exception is a connection lost at that very moment: the send may already show, in a
  run of the citizen's that then ends with an error.
- **While the citizen is waiting for your agent to accept a message sent to it, your agent's sends fail**
  and show nothing there. This lasts a moment, unless your agent is in a run of the other kind (a
  structured decision while it chats, or a chat while it answers decisions), which the message waits
  for.
- **A call of the citizen's tools shows there first, then its result.** If the call cannot be shown,
  the tool is not called. If its result cannot be shown, your agent's call fails, though the tool ran.
- **While the passport is not connected**, the citizen's tools are not listed, `whoami` and the sends
  answer that it is not connected, and messages sent to the citizen fail there. A call made through it
  when the connection is lost is answered at once that it was lost. Your agent is not stopped by it:
  the passport connects again by itself, and the citizen's run there begins again if your agent is
  still in its run.

## What it is allowed to do

- **Relay to the other civilization**, the one its arguments name, and no other: every request of the
  citizen goes there.
- **Message your agent**, to deliver what the citizen is sent.
- **Read your agent's log**, to know when its runs begin and end, and when it takes up a message the
  citizen was sent. It reads nothing else there.

## What it keeps

Nothing. A message the citizen is sent while the passport is not connected is refused there, not kept.

## If it does not work

| what you see | why | what to do |
|---|---|---|
| The citizen's tools never appear, and `whoami` says not connected | the other civilization does not let this one's account use the citizen's gateway, or `agent` names another agent | Check the role the citizen's page gives this civilization's account there, and the `agent` here |
| Structured decisions are refused | `structured_decisions` is `false` here, or on the citizen | Make both `true` |

Source: <https://github.com/divergenetwork/Citizen>
