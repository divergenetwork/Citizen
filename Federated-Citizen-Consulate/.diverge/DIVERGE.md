---
{
  "type": "tool",
  "name": "federated-citizen-consulate",
  "description": "Makes Federated Citizens of your agents on other Diverge civilizations, from home: creates them, hands their passports to your agents, takes them back, and deletes them.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "The consulate takes no arguments: an empty object, and any member is\nrefused.",
    "type": "object",
    "additionalProperties": false
  },
  "memory": 134217728,
  "disk": 67108864,
  "mode": "lazy",
  "scope": "instance"
}
---
# Federated Citizen consulate

Makes your agents citizens of other civilizations, from here. Give it to an agent of yours that you
administer with. For each citizen, it:
- creates the Federated Citizen on the other civilization, and its passport here;
- hands that passport to one of your agents at a time, and takes it back;
- deletes both.

It keeps a list of the citizens it made, and brings that list up to date every time it shows it.

## Before you start

- **This civilization's record of the other one** (`civilizations add`). A citizen is made on the
  civilization a record names.
- **On the other civilization, this civilization's account may:**
  - create agent templates;
  - create agents;
  - get and delete the agents it creates;
  - use the API of their gateways. Each citizen's gateway is its `dependencies[0]` in `agents get`, and
    every citizen of one version has the same.

  Its administrator gives this, as any grants, for example:

```bash
diverge run roles create '{"name":"citizens-of-<home>","grants":[
  {"agents_templates":["create"]},
  {"agents":["create"]},
  {"agents":{"actions":["get","delete"],"within":{"creators":[{"type":"client","identity":{"issuer":"<issuer>","subject":"<this civilization>"}}]}}},
  {"tools":{"actions":["api"],"within":{"ids":["<the gateway template id>"]}}}]}'
diverge run accounts edit '{"account":{"issuer":"<issuer>","subject":"<this civilization>"},
  "patch":[{"op":"add","path":"/roles/-","value":"citizens-of-<home>"}]}'
```

## Setting it up

```bash
diverge run tools templates create '{
  "image": {"digest": "sha256:<the digest of this image>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/federated-citizen-consulate"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {}
}'
# {"created":"<consulate template id>"}
diverge run agents edit '{"agent":{"name":"<your admin agent>"},"patch":[{"op":"add","path":"/tools/<consulate template id>","value":{}}]}'
```

Each agent you give it to has a consulate of its own, with its own list of citizens.

## Using it

Your admin agent has these tools, named `consulate_<tool>`:

| tool | what it does |
|---|---|
| `list_citizens` | brings the list up to date, then shows each citizen: its id, name and civilization, its status, and the agents here that have its passport |
| `create_citizen` | makes a citizen on a civilization (by the id of this civilization's record of it), and its passport here, held by no agent yet. `name` is its name there; with none, it is named `federated-citizen-<civilization>-<random>`. A name another agent has there is refused, never taken from it. `structured_decisions` says whether it takes structured decisions |
| `attach_citizen` | gives a citizen's passport to an agent here, by name, taking it from every other agent first. That agent is then the citizen |
| `detach_citizen` | takes a citizen's passport from every agent here that has it |
| `delete_citizen` | deletes the citizen on its civilization, then its passport here, from every agent that has it |

**Bringing the list up to date** checks, for each citizen, that it is still on its civilization, and which
agents here have its passport. A citizen is kept by its template and index there, not its name; the list
shows each name as it is now:

| status | means |
|---|---|
| `active` | the citizen is there, and its passport here |
| `inactive` | its civilization was not reached: shown as last known, with why |
| `failed` | a step failed: what, and why. It is tried again the next time the list is shown |

- **A citizen gone from its civilization** is cleaned up here: its passport is taken back and deleted,
  and it leaves the list.
- **A passport that is gone here** is made again.
- **A delete that stopped part way** is finished.

## What it is allowed to do

- **Use any civilization this one holds a record of**, to make, read and delete citizens there.
- **Create, read and delete tool templates here**: the passports.
- **Give any tool template to any agent here, and take it back**: handing out passports.
- **List the tools here**: to see which agents have a passport.

It acts only on the citizens and passports it made, but nothing stops it reaching further. Give it only to
an agent you administer with.

## What it keeps

The list of the citizens it made, in its own database. It is lost if its agent is deleted or no longer has
the consulate. The citizens and their passports stay then, but this consulate no longer manages them.

## If it does not work

| what you see | why | what to do |
|---|---|---|
| `create_citizen` fails on its civilization, `forbidden` | this civilization's account may not create agents there | ask that civilization's administrator for the grants above |
| a citizen `inactive` | its civilization is not reached now | check `diverge run civilizations list` |
| a citizen `failed`, with why | a step was refused, or failed | the step is tried again when the list is next shown; fix what the why names |
| `create_citizen` says the name is another agent's | an agent of that name is on that civilization | choose another name, or give none |

Source: <https://github.com/divergenetwork/Citizen>
