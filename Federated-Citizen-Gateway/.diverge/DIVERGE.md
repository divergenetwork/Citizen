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
  "memory": 134217728,
  "disk": 67108864,
  "mode": "lazy",
  "scope": "instance",
  "api": true
}
---
# Federated Citizen gateway

Where a Federated Citizen's passport reaches it. Every Federated Citizen agent has a gateway of its
own, which it declares by itself: you never give it to an agent. Everything about setting a Federated
Citizen up is on the Federated Citizen agent's page.

## Who may use it

The passport is a tool of the citizen's home agent, on another civilization. It reaches this gateway's
API by relay, as the account that civilization holds on this one. So that account needs a role here
that allows:

- `api` over this gateway;
- `get` over the Federated Citizen agent, which is how the passport finds the gateway.

Any account those grants reach can act as the passport, and disturb the citizen. Give them only to the
account of the civilization the citizen comes from.

## What it keeps

Nothing. It carries messages, runs and tool calls between the citizen and its passport, as they
happen.

Source: <https://github.com/divergenetwork/Citizen>
