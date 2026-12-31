---
{
  "type": "tool",
  "name": "federated-citizen-gateway",
  "description": "Where a Federated Citizen's passport reaches it, from the home civilization, by relay: its messages, its runs, its tools.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "The gateway takes no arguments: `{}`. Any member is refused.",
    "type": "object",
    "additionalProperties": false
  },
  "memory": 100663296,
  "disk": 67108864,
  "mode": "lazy",
  "scope": "instance",
  "api": true
}
---
# Federated Citizen gateway

Where a Federated Citizen's passport reaches it. Every Federated Citizen agent has a gateway of its own.
How to set a citizen up is on the
[Federated Citizen](https://diverge.network/registry/diverge/federated-citizen) agent's page.

## Setting it up

The `federated-citizen-consulate` tool makes this template with the citizen's. By hand:

```json
{
  "image": {"digest": "sha256:<the digest of this image>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/federated-citizen-gateway"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {},
  "authorizer": "admin"
}
```

List its id in the citizen's template, in `tools` and in its `gateway` argument. Do not give it to any
other agent.

## Who may use it

The passport is a tool of the citizen's home agent, on another civilization. It reaches this gateway by
relay, as the account that civilization has here. That account's authorizer must allow `tools/api` on this
gateway.

Whoever is allowed that can act as the passport, and disturb the citizen. Allow it only to the account of
the civilization the citizen comes from.

## What it is allowed to do

| Request | Of what | Why |
|---|---|---|
| `agents/connect` | its own agent | to use the citizen's tools for its home agent |
| `agents/get` | its own agent | to say which agent the citizen is |

- **`"admin"`** allows both. The gateway makes no others.
- **`"none"`** refuses both: the home agent would have none of the citizen's tools.
- **An authorizer tool of your own** must allow `agents/connect`. Without `agents/get`, `whoami` fails.

## What it keeps

Nothing. It carries messages, runs and tool calls between the citizen and its passport, as they
happen.

Source: <https://github.com/divergenetwork/Citizen>
