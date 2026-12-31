---
{
  "type": "tool",
  "name": "federated-citizen-consulate",
  "description": "Makes your agents Federated Citizens of other civilizations, from home: creates, hands out, takes back and deletes them.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "The consulate takes no arguments: an empty object, and any member is\nrefused.",
    "type": "object",
    "additionalProperties": false
  },
  "memory": 100663296,
  "disk": 67108864,
  "mode": "lazy",
  "scope": "instance",
  "authorizer": true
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

- **This civilization's record of the other one.** A citizen is made on the civilization a record names.
- **An account for this civilization on the other one**, whose authorizer there allows, relayed from here:

| Request there | Of what |
|---|---|
| `tools/templates/create` | the template of the citizens' gateway |
| `agents/templates/create` | the citizens' template |
| `agents/create`, `agents/get`, `agents/delete` | the citizens |
| `tools/api` | the citizens' gateways, for their passports |

- **What judges the citizens there**: `"admin"`, or an authorizer tool on that civilization. You give it
  with each citizen, and it is the authorizer of the citizen and of its gateway. The
  [Federated Citizen](https://diverge.network/registry/diverge/federated-citizen) agent's page says what
  such a tool must allow.

## Setting it up

```json
{
  "image": {"digest": "sha256:<the digest of this image>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/federated-citizen-consulate"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {},
  "authorizer": "admin"
}
```

Attach it to the agent you administer with, or list it in that agent's template. Each agent you give it to
has a consulate of its own, with its own list of citizens.

## Using it

Your admin agent has these tools, named `consulate_<tool>`:

| tool | what it does |
|---|---|
| `list_citizens` | brings the list up to date, then shows each citizen: its id, name and civilization, its status, and the agents here that have its passport |
| `create_citizen` | makes a citizen on a civilization (by the id of this civilization's record of it), and its passport here, held by no agent yet. `name` is its name there; with none, it is named `federated-citizen-<civilization>-<random>`. A name another agent has there is refused, never taken from it. `structured_decisions` says whether it takes structured decisions. `authorizer` is what judges it there |
| `attach_citizen` | gives a citizen's passport to an agent here, by name, taking it from every other agent first. That agent is then the citizen |
| `detach_citizen` | takes a citizen's passport from every agent here that has it |
| `delete_citizen` | deletes the citizen on its civilization, then its passport here, from every agent that has it |

Making, attaching and deleting each take a `justification`: your admin agent's reason, which whoever
authorizes it reads, here and on the other civilization.

**Bringing the list up to date** checks, for each citizen, that it is still on its civilization, and which
agents here have its passport. A citizen is kept by its template and index there, not its name; the list
shows each name as it is now:

| status | means |
|---|---|
| `active` | the citizen is there, and its passport here |
| `inactive` | it could not be read on its civilization: shown as last known, with why |
| `failed` | a step failed: what, and why. It is tried again the next time the list is shown |

- **A citizen gone from its civilization** is cleaned up here: its passport is taken back and deleted,
  and it leaves the list.
- **A passport that is gone here** is made again.
- **A delete that stopped part way** is finished.

**If a creation's answer is lost**, a citizen under a name the consulate made is found by it, and kept.
Under a name you gave it is not, since the name may be another agent's: the tool says so, and you look on
that civilization before making another.

## What it is allowed to do

| Request | Of what |
|---|---|
| those in the table above | on the other civilizations, by relay |
| `tools/templates/create`, `tools/templates/get`, `tools/templates/delete` | passports |
| `agents/attach`, `agents/detach` | passports, to and from any agent here |
| `tools/list`, `tools/delete` | passports |

- **`"admin"`** allows all of them. The consulate acts only on the citizens and passports it made, but on
  the word of its agent, on any civilization this one has a record of. Give it only to an agent you
  administer with.
- **`"none"`** refuses all of them: the consulate does nothing.
- **An authorizer tool of your own** can hold it to some civilizations, or to some agents.

**It is itself the authorizer of every passport it makes.** It lets a passport reach its own citizen's
gateway, message the agent that has it, and read that agent's log, and nothing else. So while a passport it
made exists, neither the consulate nor its agent can be deleted: delete its citizens first.

## What it keeps

The list of the citizens it made, until it is deleted.

Deleting a citizen leaves its two templates on the other civilization: other citizens may be made of them.

## If it does not work

| what you see | why | what to do |
|---|---|---|
| a tool answers that this consulate is not authorized | its own authorizer refused the request, or the other civilization refused this one's account; the answer has the refusal's words | allow it, and ask again |
| `create_citizen` says there is no such authorizer there | `authorizer` names a tool that is not on the other civilization, or whose image is no authorizer | name one that is |
| a citizen `inactive` | its civilization is not reached now, or refused to show it | read the why beside it |
| a citizen `failed`, with why | a step was refused, or failed | the step is tried again when the list is next shown; fix what the why names |
| `create_citizen` says the name is another agent's | an agent of that name is on that civilization | choose another name, or give none |

Source: <https://github.com/divergenetwork/Citizen>
