//! What the consulate does: make citizens on other civilizations and their
//! passports here, hand the passports out, take them back, delete both,
//! and keep its record in step with what is really there.
//!
//! The rules:
//!
//! 1. **A citizen is made on its civilization first**, by relay to the
//!    civilization a create names: the agent template there (made where it
//!    is not), then the agent, under the name given, or else
//!    `federated-citizen-{civilization}-{random}`. A name given that is
//!    taken there is refused: the civilization never takes a name from
//!    another agent. A name made that is taken is made again. The citizen
//!    is read once by its name, for its template and index, and is named
//!    by those from then on: nothing is kept by name, which can change.
//!    A list shows the names as they are now. The record is kept as soon as the citizen is
//!    there; its passport here, a tool template naming that citizen, is
//!    made after.
//! 2. **A citizen is deleted there first**, then its passport is taken
//!    from every agent here that has it, then the passport is deleted, then
//!    the record. A step that fails stops it: the record stays, marked as
//!    being deleted and why it failed, and the delete is finished when the
//!    record is next synchronized.
//! 3. **A passport is had by at most one agent.** Attaching takes it from
//!    every other agent that has it first; detaching takes it from every
//!    agent that has it.
//! 4. **Listing synchronizes every record first**: a citizen no longer
//!    there has its passport taken back and deleted here, and its record
//!    removed; a civilization not reached shows the record `inactive`; a
//!    record whose passport is gone has it made again, the same template,
//!    since a template is named by what it is. A step that fails shows the
//!    record `failed`, with what failed and why.
//! 5. One request of the consulate at a time ([`mcp`](crate::mcp)).

use serde_json::{Value, json};

use crate::store::{NotAdded, Record, Store};

/// An agent here that has a passport: how a request names it, and its
/// name, where it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    /// The agent, as a request names it.
    pub agent: Value,
    /// Its name, where it has one.
    pub name: Option<String>,
}

impl Holder {
    /// How a list shows it: its name, or its template and index.
    fn shown(&self) -> Value {
        match &self.name {
            Some(name) => Value::String(name.clone()),
            None => self.agent.clone(),
        }
    }
}

/// An agent on another civilization, as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its agent template there.
    pub template: String,
    /// Its index there.
    pub index: u64,
    /// Its name there, where it has one.
    pub name: Option<String>,
}

/// The civilization, and the ones reached through it: every request the
/// consulate makes. Each failure is why, in words.
pub(crate) trait Civilization {
    /// The citizen's agent template there, made where it is not: its id.
    async fn foreign_template(&self, civilization: &str, structured_decisions: bool) -> Result<String, String>;
    /// The citizen there, made from the template under the name: `false`
    /// where the name is another agent's there, and nothing was made.
    async fn foreign_create(&self, civilization: &str, template: &str, name: &str) -> Result<bool, String>;
    /// The agent there, as a request names it, as it is now; or `None`
    /// where there is none.
    async fn foreign_find(&self, civilization: &str, agent: Value) -> Result<Option<Found>, String>;
    /// The agent there of the template and index, deleted; one not there
    /// counts as deleted.
    async fn foreign_delete(&self, civilization: &str, template: &str, index: u64) -> Result<(), String>;
    /// The passport of the citizen there, made where it is not: its id.
    async fn passport(&self, civilization: &str, template: &str, index: u64, structured_decisions: bool) -> Result<String, String>;
    /// Whether the tool template of the id is here.
    async fn template_exists(&self, id: &str) -> Result<bool, String>;
    /// The tool template of the id deleted; one not here counts as deleted.
    async fn delete_template(&self, id: &str) -> Result<(), String>;
    /// The agents here that have the tool template of the id.
    async fn holders(&self, id: &str) -> Result<Vec<Holder>, String>;
    /// The tool template given to the agent of the name.
    async fn attach(&self, agent: &str, id: &str) -> Result<(), String>;
    /// The tool template taken from the agent; one gone counts as taken.
    async fn detach(&self, holder: &Holder, id: &str) -> Result<(), String>;
    /// A random string, for a name made (rule 1).
    async fn random(&self) -> Result<String, String>;
}

/// The consulate: the civilization it works through, and its record.
pub struct Consulate<C> {
    pub civilization: C,
    pub store: Store,
}

/// A step's failure, as a record keeps it: what failed, and why.
fn failure(what: &str, why: &str) -> String {
    format!("{what}: {why}")
}

impl<C: Civilization> Consulate<C> {
    /// Rule 3: the passport taken from every agent that has it, but the
    /// agent of the name `keep`, where one is given; the holders kept.
    async fn unhold(&self, passport: &str, keep: Option<&str>) -> Result<Vec<Holder>, String> {
        let holders = self.civilization.holders(passport).await.map_err(|why| failure("reading which agents have its passport", &why))?;
        let mut kept = Vec::new();
        for holder in holders {
            if keep.is_some() && holder.name.as_deref() == keep {
                kept.push(holder);
                continue;
            }
            self.civilization.detach(&holder, passport).await.map_err(|why| failure("taking its passport from an agent", &why))?;
        }
        Ok(kept)
    }

    /// Rule 4: the record's passport, made again where it is missing.
    async fn passport(&self, record: &Record) -> Result<String, String> {
        if let Some(passport) = &record.passport
            && self.civilization.template_exists(passport).await.map_err(|why| failure("reading its passport", &why))?
        {
            return Ok(passport.clone());
        }
        let passport = self.civilization.passport(&record.civilization, &record.foreign_template, record.foreign_index, record.structured_decisions).await.map_err(|why| failure("making its passport", &why))?;
        self.store.set_passport(record.id, Some(&passport)).await.map_err(|why| failure("recording its passport", &why))?;
        Ok(passport)
    }

    /// Rules 2 and 4: everything of the record's here let go of, and the
    /// record removed.
    async fn forget(&self, record: &Record) -> Result<(), String> {
        if let Some(passport) = &record.passport {
            self.unhold(passport, None).await?;
            self.civilization.delete_template(passport).await.map_err(|why| failure("deleting its passport", &why))?;
        }
        self.store.remove(record.id).await.map_err(|why| failure("removing its record", &why))
    }

    /// Rule 2: the record's citizen deleted, then everything of it here.
    async fn deleted(&self, record: &Record) -> Result<(), String> {
        self.civilization.foreign_delete(&record.civilization, &record.foreign_template, record.foreign_index).await.map_err(|why| failure("deleting the citizen on its civilization", &why))?;
        self.forget(record).await
    }

    /// A step that failed, kept on the record: the failure, as it is.
    async fn failed(&self, record: &Record, why: String) -> String {
        if let Err(error) = self.store.set_status(record.id, Some(&why)).await {
            return format!("{why}; and that could not be recorded: {error}");
        }
        why
    }

    /// How a list shows a record, with the citizen's name as it is now,
    /// where it is known.
    fn shown(record: &Record, name: Option<&str>, status: &str, why: Option<&str>, holders: &[Holder]) -> Value {
        let mut shown = json!({
            "id": record.id,
            "name": name,
            "civilization": record.civilization,
            "citizen": { "template": record.foreign_template, "index": record.foreign_index },
            "structured_decisions": record.structured_decisions,
            "status": status,
            "agents": holders.iter().map(Holder::shown).collect::<Vec<_>>(),
        });
        if let Some(why) = why {
            shown["why"] = Value::String(why.to_string());
        }
        shown
    }

    /// Rule 4: one record synchronized; how a list shows it, or `None`
    /// where it is gone.
    async fn synchronized(&self, record: Record) -> Option<Value> {
        if record.deleting {
            return match self.deleted(&record).await {
                Ok(()) => None,
                Err(why) => {
                    let why = self.failed(&record, why).await;
                    Some(Self::shown(&record, None, "failed", Some(&format!("deleting it: {why}")), &[]))
                }
            };
        }
        let found = self.civilization.foreign_find(&record.civilization, json!({ "template": record.foreign_template, "index": record.foreign_index })).await;
        match found {
            Ok(None) => match self.forget(&record).await {
                Ok(()) => None,
                Err(why) => {
                    let why = self.failed(&record, format!("it is gone from its civilization, and {why}")).await;
                    Some(Self::shown(&record, None, "failed", Some(&why), &[]))
                }
            },
            Err(why) => {
                let holders = match &record.passport {
                    Some(passport) => self.civilization.holders(passport).await.unwrap_or_default(),
                    None => Vec::new(),
                };
                Some(Self::shown(&record, None, "inactive", Some(&format!("its civilization was not reached: {why}")), &holders))
            }
            Ok(Some(found)) => {
                let holders = async {
                    let passport = self.passport(&record).await?;
                    self.civilization.holders(&passport).await.map_err(|why| failure("reading which agents have its passport", &why))
                }
                .await;
                match holders {
                    Ok(holders) => {
                        if record.status.is_some() {
                            let _ = self.store.set_status(record.id, None).await;
                        }
                        Some(Self::shown(&record, found.name.as_deref(), "active", None, &holders))
                    }
                    Err(why) => {
                        let why = self.failed(&record, why).await;
                        Some(Self::shown(&record, None, "failed", Some(&why), &[]))
                    }
                }
            }
        }
    }

    /// Rule 4: every record, synchronized, as a list shows it.
    pub async fn list(&self) -> Result<Vec<Value>, String> {
        let mut listed = Vec::new();
        for record in self.store.all().await.map_err(|why| failure("reading the records", &why))? {
            if let Some(shown) = self.synchronized(record).await {
                listed.push(shown);
            }
        }
        Ok(listed)
    }

    /// Rule 1: the citizen made on the civilization from the template,
    /// under the name given, or one made; the name it has.
    async fn made(&self, civilization: &str, template: &str, name: Option<&str>) -> Result<String, String> {
        if let Some(name) = name {
            return match self.civilization.foreign_create(civilization, template, name).await.map_err(|why| failure("making the citizen on its civilization", &why))? {
                true => Ok(name.to_string()),
                false => Err(format!("the name {name} is another agent's on {civilization}: choose another, or give none")),
            };
        }
        loop {
            let random = self.civilization.random().await.map_err(|why| failure("making a name", &why))?;
            let name = format!("federated-citizen-{civilization}-{random}");
            if self.civilization.foreign_create(civilization, template, &name).await.map_err(|why| failure("making the citizen on its civilization", &why))? {
                return Ok(name);
            }
        }
    }

    /// Rule 1: a citizen made on the civilization, under the name given or
    /// one made, and its passport here; how a list shows it.
    pub async fn create(&self, civilization: &str, name: Option<&str>, structured_decisions: bool) -> Result<Value, String> {
        let template = self.civilization.foreign_template(civilization, structured_decisions).await.map_err(|why| failure("making the citizen's template on its civilization", &why))?;
        let name = self.made(civilization, &template, name).await?;
        let Some(found) = self.civilization.foreign_find(civilization, json!({ "name": name })).await.map_err(|why| failure("reading the citizen made", &why))? else {
            return Err("the citizen made was not found on its civilization".to_string());
        };
        let new = Record { id: 0, civilization: civilization.to_string(), foreign_template: found.template, foreign_index: found.index, structured_decisions, passport: None, status: None, deleting: false };
        let id = match self.store.add(&new).await {
            Ok(id) => id,
            Err(not_added) => {
                let why = match not_added {
                    NotAdded::Taken => "that citizen was recorded meanwhile".to_string(),
                    NotAdded::Failed(why) => why,
                };
                // Not kept, so not left there.
                let undone = match self.civilization.foreign_delete(civilization, &new.foreign_template, new.foreign_index).await {
                    Ok(()) => "it was deleted there again".to_string(),
                    Err(error) => format!("it is still there, and could not be deleted: {error}"),
                };
                return Err(format!("the citizen was made, but not recorded ({why}); {undone}"));
            }
        };
        let record = Record { id, ..new };
        match self.passport(&record).await {
            Ok(_) => Ok(Self::shown(&record, Some(&name), "active", None, &[])),
            Err(why) => {
                let why = self.failed(&record, why).await;
                Ok(Self::shown(&record, Some(&name), "failed", Some(&why), &[]))
            }
        }
    }

    /// The record of the id, where it is kept and not being deleted.
    async fn record(&self, id: i64) -> Result<Record, String> {
        match self.store.get(id).await.map_err(|why| failure("reading the records", &why))? {
            Some(record) if !record.deleting => Ok(record),
            Some(_) => Err(format!("citizen {id} is being deleted")),
            None => Err(format!("this consulate has no citizen {id}")),
        }
    }

    /// Rule 2: the citizen of the id deleted, there and here.
    pub async fn delete(&self, id: i64) -> Result<Value, String> {
        let record = match self.store.get(id).await.map_err(|why| failure("reading the records", &why))? {
            Some(record) => record,
            None => return Err(format!("this consulate has no citizen {id}")),
        };
        self.store.set_deleting(id).await.map_err(|why| failure("marking it as being deleted", &why))?;
        match self.deleted(&record).await {
            Ok(()) => Ok(json!({ "deleted": id })),
            Err(why) => Err(format!("{}; the delete is finished when the citizens are next listed", self.failed(&record, why).await)),
        }
    }

    /// Rule 3: the passport of the citizen of the id given to the agent of
    /// the name, and taken from every other.
    pub async fn attach(&self, id: i64, agent: &str) -> Result<Value, String> {
        let record = self.record(id).await?;
        let passport = self.passport(&record).await?;
        let kept = self.unhold(&passport, Some(agent)).await?;
        if kept.is_empty() {
            self.civilization.attach(agent, &passport).await.map_err(|why| failure("giving its passport to the agent", &why))?;
        }
        Ok(json!({ "id": id, "agent": agent }))
    }

    /// Rule 3: the passport of the citizen of the id taken from every agent
    /// that has it.
    pub async fn detach(&self, id: i64) -> Result<Value, String> {
        let record = self.record(id).await?;
        if let Some(passport) = &record.passport {
            self.unhold(passport, None).await?;
        }
        Ok(json!({ "id": id, "agents": [] }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use tokio::sync::Mutex;

    /// Two civilizations, as a test keeps them: the agents there, by
    /// name, and here the templates and who has each.
    #[derive(Debug, Default)]
    struct World {
        reachable: bool,
        there: BTreeMap<String, u64>,
        templates: BTreeSet<String>,
        held: BTreeMap<String, BTreeSet<String>>,
        failing: Option<&'static str>,
        log: Vec<String>,
        taken: BTreeSet<String>,
        drawn: u64,
    }

    struct Fake(Mutex<World>);

    fn fake() -> Consulate<Fake> {
        Consulate { civilization: Fake(Mutex::new(World { reachable: true, ..World::default() })), store: Store::memory() }
    }

    impl Fake {
        async fn step(&self, what: &'static str) -> Result<tokio::sync::MutexGuard<'_, World>, String> {
            let mut world = self.0.lock().await;
            world.log.push(what.to_string());
            if world.failing == Some(what) {
                return Err(format!("{what} failed"));
            }
            Ok(world)
        }
    }

    impl Civilization for Fake {
        async fn foreign_template(&self, _: &str, _: bool) -> Result<String, String> {
            drop(self.step("foreign_template").await?);
            Ok("ft".into())
        }
        async fn foreign_create(&self, _: &str, _: &str, name: &str) -> Result<bool, String> {
            let mut world = self.step("foreign_create").await?;
            if world.there.contains_key(name) || world.taken.contains(name) {
                return Ok(false);
            }
            let index = world.there.len() as u64;
            world.there.insert(name.into(), index);
            Ok(true)
        }
        async fn foreign_find(&self, _: &str, agent: Value) -> Result<Option<Found>, String> {
            let world = self.step("foreign_find").await?;
            if !world.reachable {
                return Err("unreachable".into());
            }
            let found = |(name, index): (&String, &u64)| Found { template: "ft".into(), index: *index, name: Some(name.clone()) };
            Ok(match agent.get("name").and_then(Value::as_str) {
                Some(name) => world.there.get_key_value(name).map(found),
                None => world.there.iter().find(|(_, index)| Some(**index) == agent["index"].as_u64()).map(found),
            })
        }
        async fn foreign_delete(&self, _: &str, _: &str, index: u64) -> Result<(), String> {
            let mut world = self.step("foreign_delete").await?;
            world.there.retain(|_, there| *there != index);
            Ok(())
        }
        async fn passport(&self, _: &str, _: &str, index: u64, _: bool) -> Result<String, String> {
            let mut world = self.step("passport").await?;
            let id = format!("p{index}");
            world.templates.insert(id.clone());
            Ok(id)
        }
        async fn template_exists(&self, id: &str) -> Result<bool, String> {
            Ok(self.step("template_exists").await?.templates.contains(id))
        }
        async fn delete_template(&self, id: &str) -> Result<(), String> {
            let mut world = self.step("delete_template").await?;
            world.templates.remove(id);
            world.held.remove(id);
            Ok(())
        }
        async fn holders(&self, id: &str) -> Result<Vec<Holder>, String> {
            let world = self.step("holders").await?;
            Ok(world.held.get(id).into_iter().flatten().map(|name| Holder { agent: json!({ "name": name }), name: Some(name.clone()) }).collect())
        }
        async fn attach(&self, agent: &str, id: &str) -> Result<(), String> {
            let mut world = self.step("attach").await?;
            world.held.entry(id.into()).or_default().insert(agent.into());
            Ok(())
        }
        async fn detach(&self, holder: &Holder, id: &str) -> Result<(), String> {
            let mut world = self.step("detach").await?;
            if let Some(held) = world.held.get_mut(id) {
                held.remove(holder.name.as_deref().unwrap_or_default());
            }
            Ok(())
        }
        async fn random(&self) -> Result<String, String> {
            let mut world = self.step("random").await?;
            world.drawn += 1;
            Ok(format!("r{}", world.drawn))
        }
    }

    async fn world(consulate: &Consulate<Fake>) -> tokio::sync::MutexGuard<'_, World> {
        consulate.civilization.0.lock().await
    }

    #[tokio::test]
    async fn a_citizen_is_made_there_then_its_passport_here() {
        let consulate = fake();
        let made = consulate.create("4fT9qZ", Some("ann"), true).await.unwrap();
        assert_eq!(made["status"], "active");
        assert_eq!(made["citizen"], json!({ "template": "ft", "index": 0 }));
        let log = world(&consulate).await.log.clone();
        assert_eq!(log, ["foreign_template", "foreign_create", "foreign_find", "passport"]);
        assert!(consulate.create("4fT9qZ", Some("ann"), true).await.is_err(), "one of a name");
        let record = consulate.store.get(1).await.unwrap().unwrap();
        assert_eq!(record.passport.as_deref(), Some("p0"));
    }

    #[tokio::test]
    async fn a_name_is_never_taken_and_one_is_made_where_none_is_given() {
        let consulate = fake();
        world(&consulate).await.taken.insert("bob".into());
        let refused = consulate.create("4fT9qZ", Some("bob"), true).await.unwrap_err();
        assert!(refused.contains("another agent's"), "{refused}");
        world(&consulate).await.taken.insert("federated-citizen-4fT9qZ-r1".into());
        let made = consulate.create("4fT9qZ", None, true).await.unwrap();
        assert_eq!(made["name"], "federated-citizen-4fT9qZ-r2", "a name made that is taken is made again");
        assert_eq!(made["citizen"], json!({ "template": "ft", "index": 0 }));
    }

    #[tokio::test]
    async fn a_passport_not_made_is_made_when_next_listed() {
        let consulate = fake();
        world(&consulate).await.failing = Some("passport");
        let made = consulate.create("4fT9qZ", Some("ann"), true).await.unwrap();
        assert_eq!(made["status"], "failed", "the citizen is there, and kept");
        world(&consulate).await.failing = None;
        let listed = consulate.list().await.unwrap();
        assert_eq!(listed[0]["status"], "active");
        assert_eq!(consulate.store.get(1).await.unwrap().unwrap().status, None, "the failure is let go of");
    }

    #[tokio::test]
    async fn a_passport_is_had_by_at_most_one_agent() {
        let consulate = fake();
        consulate.create("4fT9qZ", Some("ann"), true).await.unwrap();
        consulate.attach(1, "alice").await.unwrap();
        world(&consulate).await.held.get_mut("p0").unwrap().insert("stray".into());
        consulate.attach(1, "bob").await.unwrap();
        assert_eq!(world(&consulate).await.held["p0"], BTreeSet::from(["bob".to_string()]));
        consulate.attach(1, "bob").await.unwrap();
        assert_eq!(consulate.list().await.unwrap()[0]["agents"], json!(["bob"]));
        consulate.detach(1).await.unwrap();
        assert!(world(&consulate).await.held["p0"].is_empty());
    }

    #[tokio::test]
    async fn a_delete_goes_there_then_here_and_is_finished_later_where_it_stopped() {
        let consulate = fake();
        consulate.create("4fT9qZ", Some("ann"), true).await.unwrap();
        consulate.attach(1, "alice").await.unwrap();
        world(&consulate).await.failing = Some("delete_template");
        assert!(consulate.delete(1).await.is_err());
        assert!(world(&consulate).await.there.is_empty(), "deleted there first");
        assert!(world(&consulate).await.held["p0"].is_empty(), "then taken back here");
        assert!(consulate.attach(1, "bob").await.is_err(), "being deleted");
        assert_eq!(consulate.list().await.unwrap()[0]["status"], "failed");
        world(&consulate).await.failing = None;
        assert!(consulate.list().await.unwrap().is_empty(), "finished when next listed");
        assert!(world(&consulate).await.templates.is_empty());
    }

    #[tokio::test]
    async fn a_citizen_gone_there_is_cleaned_up_here_and_one_not_reached_is_inactive() {
        let consulate = fake();
        consulate.create("4fT9qZ", Some("ann"), true).await.unwrap();
        consulate.create("4fT9qZ", Some("bea"), true).await.unwrap();
        consulate.attach(1, "alice").await.unwrap();
        world(&consulate).await.reachable = false;
        let listed = consulate.list().await.unwrap();
        assert_eq!((listed[0]["status"].clone(), listed[0]["agents"].clone()), (json!("inactive"), json!(["alice"])));
        let mut world_now = world(&consulate).await;
        world_now.reachable = true;
        world_now.there.remove("ann");
        drop(world_now);
        let listed = consulate.list().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["name"], "bea");
        assert!(!world(&consulate).await.templates.contains("p0"), "its passport deleted");
        assert!(world(&consulate).await.held.get("p0").is_none_or(BTreeSet::is_empty));
    }
}
