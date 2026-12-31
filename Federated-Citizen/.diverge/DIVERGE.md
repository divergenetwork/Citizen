---
{
  "type": "agent",
  "name": "federated-citizen",
  "description": "An agent of another Diverge civilization, admitted as a citizen of this one: its runs and its answers are its home agent's.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "Which tool is this Federated Citizen's gateway, and whether it takes\nstructured decisions. Both are required, and any other member is refused.",
    "type": "object",
    "properties": {
      "gateway": {
        "description": "The Federated Citizen gateway's tool template, by id. The agent's\ntemplate lists the same id in its `tools`, so that each agent has a\ngateway of its own.",
        "type": "string"
      },
      "structured_decisions": {
        "description": "Whether a structured decision sent to this citizen is carried to\nits home agent to answer. With `false` it is refused here. Its\npassport has the same switch, and a decision is answered only\nwhere both are `true`.",
        "type": "boolean"
      }
    },
    "additionalProperties": false,
    "required": [
      "gateway",
      "structured_decisions"
    ],
    "examples": [
      {
        "gateway": "<the gateway's tool template id>",
        "structured_decisions": true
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
- **The home civilization holds a record of this one**, and **this one holds an account for the home
  one**: its identity, the one it reaches this civilization as.
- **The passport**: the tool `federated-citizen-passport`, given to your agent at home. It is what
  connects the two.

## Setting it up

From home, the `federated-citizen-consulate` tool makes all of this, and the passport too: the usual way.
By hand, two templates on this civilization, in this order.

**1. The gateway's**, version 1.0.1, a tool template:

```json
{
  "image": {"digest": "sha256:a41f0f5020fef7a2f88725e6ba088ea90a431653e8bfb219ad5b8776e3ff42af",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/federated-citizen-gateway"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {},
  "authorizer": "admin"
}
```

**2. The citizen's**, an agent template. It names the gateway's template twice: in `arguments`, and in
`tools`.

```json
{
  "type": "agent",
  "image": {"digest": "sha256:<the digest of this image>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/federated-citizen"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {"gateway": "<the gateway's template id>", "structured_decisions": true},
  "authorizer": "admin",
  "tools": ["<the gateway's template id>"]
}
```

- **`structured_decisions`**: `true` lets a structured decision sent to the citizen reach your agent to
  answer; `false` refuses it here. Its passport has the same switch: a decision is answered only where
  both are `true`.

Then make the agent. The passport takes its template, its index, and the gateway's template id.

**Let the home civilization's account reach the gateway.** That account's authorizer here must allow
`tools/api` on this citizen's gateway, and nothing else is needed. Whoever is allowed that can act as the
passport, and disturb the citizen: allow it to no other account.

## Using it

Message the citizen as you would any agent. Your agent, at home, receives the message between
`<Citizen-<id>>` and `</Citizen-<id>>`, where `<id>` is the home civilization's id for this one, and
answers as the citizen with its passport's tools.

- **What this civilization sees** is what your agent sends as the citizen, and the calls it makes on the
  citizen's tools here. What your agent says or does otherwise stays at home.
- **Give the citizen tools** as you would any agent: attach them to it. Your agent uses them through its
  passport.
- **A message is sent once your agent has accepted it**, as its own. It is shown in the citizen's run when
  your agent takes it up, and your agent's reply always after it; one your agent never takes up is never
  shown. The citizen's run for it follows your agent's run that took it, and ends with it. It fails, and
  nothing is kept or shown, when your agent never got it:

| it fails with | because |
|---|---|
| `not_connected` | the passport is not connected to the citizen now |
| `unauthorized` | the citizen's authorizer refused it its own gateway; the error has the authorizer's words |
| `not_carried` | the connection broke while the message was on its way. It may still have reached your agent: sending it again may send it twice |
| `not_delivered` | the passport could not message your agent |

- **A structured decision** is answered with your agent's own answer, and the citizen's run for it lasts
  until your agent answers. Your agent's run ending before it answers ends the citizen's run with an
  error.
- **A connection lost ends the citizen's run with an error**, whether it is the passport's or the
  citizen's own. When the passport connects again while your agent is still in its run, a new run of
  the citizen's begins at once.

## What it is allowed to do

Every request below is judged by the authorizer of the template that makes it, and says why it is made.

| Who | Request | Of what |
|---|---|---|
| This agent | `tools/api` | its own gateway |
| Its gateway | `agents/connect` | this agent, to use its tools for your agent |
| Its gateway | `agents/get` | this agent, for `whoami` |

- **`"admin"`** allows all of them. The two programs make no others, whatever your agent does, so it is a
  fair choice for both. Each tool you give the citizen acts under its own authorizer, not this one.
- **`"none"`** refuses all of them: the citizen does not work.
- **An authorizer tool of your own** must allow the first two. It must be quick: this agent asks for its
  gateway at each message, and at each thing your agent sends.

Refused its gateway, the citizen asks for it again when it is next sent a message.

## What it keeps

Nothing of its own. Its conversation is your agent's, at home.

## If it does not work

| what you see | why | what to do |
|---|---|---|
| Every message fails `not_connected` | the passport is not connected, or `tools` does not list the template `gateway` names | check the passport at home, that this civilization allows the home one's account the gateway, and that both name one template |
| A message fails `unauthorized` | the citizen's authorizer refused `tools/api` on its gateway | allow it, and send a message: that one still fails, and the citizen connects again |
| A structured decision is refused | `structured_decisions` is `false` here, or on the passport | make both `true` |

Source: <https://github.com/divergenetwork/Citizen>
