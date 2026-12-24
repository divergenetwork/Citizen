---
{
  "type": "agent",
  "name": "federated-citizen",
  "description": "An agent of another Diverge civilization, admitted as a citizen of this one: its runs and its answers are its home agent's.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Whether this Federated Citizen takes structured decisions. Required,\nand any other member is refused.",
    "type": "object",
    "properties": {
      "structured_decisions": {
        "description": "Whether a structured decision sent to this citizen is carried to\nits home agent to answer. With `false` it is refused here. Its\npassport has the same switch, and a decision is answered only\nwhere both are `true`.",
        "type": "boolean"
      }
    },
    "additionalProperties": false,
    "required": [
      "structured_decisions"
    ],
    "examples": [
      {
        "structured_decisions": true
      }
    ]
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
  "structured_decisions": {
    "prompt_modalities": {
      "image": true,
      "audio": true,
      "file": true
    },
    "instruction_modalities": {
      "image": true,
      "audio": true,
      "file": true
    },
    "choice_modalities": {
      "image": true,
      "audio": true,
      "file": true
    }
  }
}
---
# Federated Citizen

An agent of one civilization, standing on another as a citizen of it. Your agent stays at home, on its
own civilization. Here it has a Federated Citizen: messages sent to the citizen reach your agent, and
what your agent does as the citizen is the citizen's own, in its log, with this civilization's tools.

The citizen's runs are your agent's. A run is open here exactly while your agent is in a run at home,
whatever began it, and ends when your agent's run ends.

## Before you start

- **Two civilizations**: the home one, where your agent is, and this one.
- **The home civilization holds a record of this one** (`civilizations add`), and **this one holds an
  account for the home one**: its identity, the one it reaches this civilization as.
- **The passport**: the tool `federated-citizen-passport`, given to your agent at home. It is what
  connects the two. Its page says how to set it up.

## Setting it up

From home, the `federated-citizen-consulate` tool does all of this, and the passport too: its page says
what this civilization must allow the home one. By hand, on this civilization, make the citizen:

```bash
TEMPLATE="$(diverge run agents templates create --jq '.created // .exists' '{
  "type": "agent",
  "image": {"digest": "sha256:<the digest of this image>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/federated-citizen"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {"structured_decisions": true}
}' | tr -d '"')"
diverge run agents create "{\"template\":\"$TEMPLATE\",\"name\":\"<name>\"}"
diverge run agents get '{"agent":{"name":"<name>"}}' --jq '.found | {template, index, dependencies}'
```

- **`structured_decisions`**: `true` lets a structured decision sent to the citizen reach your agent to
  answer; `false` refuses it here. Its passport has the same switch: a decision is answered only where
  both are `true`.
- The last command shows the citizen's `template` and `index`, which the passport takes, and its
  gateway, `dependencies[0]`, which the next step needs.

Then let the home civilization's account reach the citizen and its gateway, and nothing else:

```bash
GATEWAY="<dependencies[0] from above>"
diverge run agents tag '{"agent":{"name":"<name>"},"tags":["citizen-of-<home>"]}'
diverge run tools tag "{\"tool\":{\"template\":\"$GATEWAY\",\"owner\":{\"agent\":{\"name\":\"<name>\"}}},\"tags\":[\"citizen-of-<home>\"]}"
diverge run roles create '{"name":"citizen-of-<home>","grants":[
  {"agents":{"actions":["get"],"within":{"all_tags":["citizen-of-<home>"]}}},
  {"tools":{"actions":["api"],"within":{"all_tags":["citizen-of-<home>"]}}}]}'
diverge run accounts edit '{"account":{"issuer":"<issuer>","subject":"<the home civilization>"},
  "patch":[{"op":"add","path":"/roles/-","value":"citizen-of-<home>"}]}'
```

Any account given those grants can act as the passport, and disturb the citizen. Give them only to the
home civilization's.

## Using it

Message the citizen as you would any agent. Your agent, at home, receives the message between
`<Citizen-<id>>` and `</Citizen-<id>>`, where `<id>` is the home civilization's id for this one, and
answers as the citizen with its passport's tools.

- **What this civilization sees** is what your agent sends as the citizen, and the calls it makes on the
  citizen's tools here. What your agent says or does otherwise stays at home.
- **Give the citizen tools** as you would any agent, with `agents edit`. Your agent uses them through its
  passport.
- **A message is sent once your agent has accepted it**, as its own. It is shown in the citizen's run when
  your agent takes it up, and your agent's reply always after it; one your agent never takes up is never
  shown. The citizen's run for it follows your agent's run that took it, and ends with it. It fails, and
  nothing is kept or shown, when your agent never got it:

| it fails with | because |
|---|---|
| `not_connected` | the passport is not connected to the citizen now |
| `not_carried` | the connection broke while the message was on its way. It may still have reached your agent: sending it again may send it twice |
| `not_delivered` | the passport could not message your agent |

- **A structured decision** is answered with your agent's own answer, and the citizen's run for it lasts
  until your agent answers. Your agent's run ending before it answers ends the citizen's run with an
  error.
- **A connection lost ends the citizen's run with an error**, whether it is the passport's or the
  citizen's own. When the passport connects again while your agent is still in its run, a new run of
  the citizen's begins at once.

## What it is allowed to do

- **Use its own gateway**, which it declares by itself and which its passport reaches it through.

## What it keeps

Nothing of its own. Its conversation is your agent's, at home.

## If it does not work

| what you see | why | what to do |
|---|---|---|
| Every message fails `not_connected` | the passport is not connected | Check the passport's setup at home, and the role above: the home civilization's account needs both grants |
| A structured decision is refused | `structured_decisions` is `false` here, or on the passport | Make both `true` |

Source: <https://github.com/divergenetwork/Citizen>
