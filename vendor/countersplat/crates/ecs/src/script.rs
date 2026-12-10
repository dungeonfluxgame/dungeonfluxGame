//! JSON transport for the standard ECS operations, with opaque string entity IDs.
//!
//! Hosts can use this boundary when the caller cannot exchange Rust values directly. All
//! operations still execute on the world owner and use the same component adapters as native Lua.
use crate::{ComponentFields, Entity, World, WorldOperation, WorldOutcome};
use serde::{Deserialize, Serialize, Serializer, ser::SerializeSeq};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::HashSet, str::FromStr};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

#[derive(Serialize)]
struct ScriptResult<T> {
    found: bool,
    value: Option<T>,
}

fn script_result<T: Serialize>(value: Option<T>) -> Result<String, String> {
    // Missing reads and write acknowledgements are common and have a fixed
    // wire representation. Avoid invoking the JSON serializer for them.
    if value.is_none() {
        return Ok(r#"{"found":false,"value":null}"#.to_owned());
    }
    serde_json::to_string(&ScriptResult { found: true, value }).map_err(|error| error.to_string())
}

struct ScriptEntityId(Entity);
impl Serialize for ScriptEntityId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

struct ScriptEntities<'a>(&'a World);
impl Serialize for ScriptEntities<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for entity in self.0.iter_entities() {
            sequence.serialize_element(&ScriptEntityId(entity))?;
        }
        sequence.end()
    }
}

struct ScriptEntityList<'a>(&'a [Entity]);
impl Serialize for ScriptEntityList<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for &entity in self.0 {
            sequence.serialize_element(&ScriptEntityId(entity))?;
        }
        sequence.end()
    }
}

#[derive(Serialize)]
struct ScriptHierarchyEntry {
    id: ScriptEntityId,
    parent: Option<ScriptEntityId>,
}

struct ScriptHierarchy<'a>(&'a World);
impl Serialize for ScriptHierarchy<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for entity in self.0.iter_entities() {
            sequence.serialize_element(&ScriptHierarchyEntry {
                id: ScriptEntityId(entity),
                parent: self.0.parent(entity).map(ScriptEntityId),
            })?;
        }
        sequence.end()
    }
}

fn script_component_result(world: &World, entity: Entity, name: &str) -> Result<String, String> {
    if !world.is_adapted_component(name) {
        return script_result(world.borrow_component_value(entity, name)?);
    }
    let mut output = Vec::with_capacity(128);
    output.extend_from_slice(br#"{"found":true,"value":"#);
    if !world.write_component_json(entity, name, &mut output)? {
        return script_result::<Value>(None);
    }
    output.push(b'}');
    String::from_utf8(output).map_err(|error| error.to_string())
}

fn script_component_field_result(
    world: &World,
    entity: Entity,
    name: &str,
    field: &str,
) -> Result<String, String> {
    let mut output = Vec::with_capacity(64);
    output.extend_from_slice(br#"{"found":true,"value":"#);
    if !world.write_component_field_json(entity, name, field, &mut output)? {
        return script_result::<Value>(None);
    }
    output.push(b'}');
    String::from_utf8(output).map_err(|error| error.to_string())
}

fn script_components_result(
    world: &World,
    entity: Entity,
    names: &[RequestName<'_>],
) -> Result<String, String> {
    world.require_alive(entity)?;
    // Preserve repeated adapter reads and last-value semantics for duplicates.
    // Avoid quadratic work for large, untrusted requests.
    let duplicates = if names.len() <= 16 {
        names.iter().enumerate().any(|(index, name)| {
            names[..index]
                .iter()
                .any(|earlier| earlier.as_ref() == name.as_ref())
        })
    } else {
        let mut seen = HashSet::with_capacity(names.len());
        names.iter().any(|name| !seen.insert(name.as_ref()))
    };
    if duplicates {
        let owned = names
            .iter()
            .map(|name| name.as_ref().to_owned())
            .collect::<Vec<_>>();
        return script_result(Some(world.read_component_values(entity, &owned)?));
    }

    let mut output = Vec::with_capacity(256);
    output.extend_from_slice(br#"{"found":true,"value":{"#);
    let mut first = true;
    for name in names {
        // Serialize directly into the response. If absent, remove the key and any
        // partial bytes an adapter wrote before returning false.
        let start = output.len();
        if !first {
            output.push(b',');
        }
        serde_json::to_writer(&mut output, name.as_ref()).map_err(|error| error.to_string())?;
        output.push(b':');
        if world.write_component_json(entity, name.as_ref(), &mut output)? {
            first = false;
        } else {
            output.truncate(start);
        }
    }
    output.extend_from_slice(b"}}");
    String::from_utf8(output).map_err(|error| error.to_string())
}

// Stream one-component query IDs straight into the JSON response. This
// avoids an intermediate Vec<Entity> and keeps adapter iteration order.
fn script_single_query_result(world: &World, name: &str) -> Result<String, String> {
    let mut output = Vec::with_capacity(128);
    output.extend_from_slice(br#"{"found":true,"value":"#);
    {
        let mut serializer = serde_json::Serializer::new(&mut output);
        let mut sequence = serializer.serialize_seq(None).map_err(|e| e.to_string())?;
        world.visit_component_entities(name, |entity| {
            sequence
                .serialize_element(&ScriptEntityId(entity))
                .map_err(|e| e.to_string())
        })?;
        sequence.end().map_err(|e| e.to_string())?;
    }
    output.push(b'}');
    String::from_utf8(output).map_err(|error| error.to_string())
}

#[derive(Deserialize)]
struct RequestName<'a>(#[serde(borrow)] Cow<'a, str>);

impl AsRef<str> for RequestName<'_> {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

// Browser scalar reads put the operation first. Borrow their strings and
// avoid buffering an internally tagged enum for these common requests.
#[derive(Deserialize)]
struct FastComponentRead<'a> {
    #[serde(rename = "op")]
    _op: serde::de::IgnoredAny,
    #[serde(borrow)]
    id: Cow<'a, str>,
    #[serde(borrow)]
    name: Cow<'a, str>,
}

#[derive(Deserialize)]
struct FastResourceRead<'a> {
    #[serde(rename = "op")]
    _op: serde::de::IgnoredAny,
    #[serde(borrow)]
    name: Cow<'a, str>,
}

// Most browser change-aware reads have the operation first and carry only
// scalar arguments, so deserialize them without the tagged enum buffer.
#[derive(Deserialize)]
struct FastGetIfChanged<'a> {
    #[serde(rename = "op")]
    _op: serde::de::IgnoredAny,
    #[serde(borrow)]
    id: Cow<'a, str>,
    #[serde(borrow)]
    name: Cow<'a, str>,
    #[serde(borrow, default)]
    revision: Option<Cow<'a, str>>,
}

// The browser's fixed event-channel lists always send this field order. A
// direct struct avoids buffering the internally tagged enum's other variants.
#[derive(Deserialize)]
struct FastDrainNext<'a> {
    #[serde(rename = "op")]
    _op: serde::de::IgnoredAny,
    #[serde(borrow)]
    names: Vec<RequestName<'a>>,
    #[serde(default)]
    start: usize,
}

#[derive(Serialize)]
struct EventBatch {
    index: usize,
    events: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ScriptOperation<'a> {
    Spawn,
    Despawn {
        id: String,
        #[serde(default)]
        recursive: bool,
    },
    IsAlive {
        #[serde(borrow)]
        id: Cow<'a, str>,
    },
    Entities,
    Hierarchy,
    StructureRevision,
    Components {
        id: String,
    },
    Query {
        #[serde(borrow)]
        components: Vec<RequestName<'a>>,
    },
    Get {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
    },
    GetField {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
        #[serde(borrow)]
        field: Cow<'a, str>,
    },
    GetIfChanged {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
        #[serde(borrow, default)]
        revision: Option<Cow<'a, str>>,
    },
    GetMany {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        names: Vec<RequestName<'a>>,
    },
    Has {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
    },
    Set {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
        value: Value,
    },
    SetField {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
        #[serde(borrow)]
        field: Cow<'a, str>,
        value: Value,
    },
    SetFields {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
        fields: ComponentFields,
    },
    Remove {
        #[serde(borrow)]
        id: Cow<'a, str>,
        #[serde(borrow)]
        name: Cow<'a, str>,
    },
    GetResource {
        #[serde(borrow)]
        name: Cow<'a, str>,
    },
    GetResourceField {
        #[serde(borrow)]
        name: Cow<'a, str>,
        #[serde(borrow)]
        field: Cow<'a, str>,
    },
    SetResource {
        #[serde(borrow)]
        name: Cow<'a, str>,
        value: Value,
    },
    RemoveResource {
        #[serde(borrow)]
        name: Cow<'a, str>,
    },
    SetParent {
        child: String,
        parent: Option<String>,
    },
    Parent {
        id: String,
    },
    Children {
        id: String,
    },
    Emit {
        #[serde(borrow)]
        name: Cow<'a, str>,
        value: Value,
    },
    Drain {
        #[serde(borrow)]
        name: Cow<'a, str>,
    },
    DrainNext {
        #[serde(borrow)]
        names: Vec<RequestName<'a>>,
        #[serde(default)]
        start: usize,
    },
    Snapshot,
}

impl World {
    /// Read a script-visible resource value without a request wrapper.
    pub fn script_resource_value_json(&self, name: &str) -> Result<Option<String>, String> {
        if name.len() > MAX_REQUEST_BYTES {
            return Err("ECS script request is too large".into());
        }
        self.get_dynamic_resource(name)
            .map(|value| serde_json::to_string(value).map_err(|e| e.to_string()))
            .transpose()
    }

    /// Read one field from an object-valued resource, retaining null/missing distinction.
    pub fn script_resource_field_json(
        &self,
        name: &str,
        field: &str,
    ) -> Result<Option<String>, String> {
        if name.len().saturating_add(field.len()) > MAX_REQUEST_BYTES {
            return Err("ECS script request is too large".into());
        }
        self.get_dynamic_resource(name)
            .and_then(Value::as_object)
            .and_then(|value| value.get(field))
            .map(|value| serde_json::to_string(value).map_err(|e| e.to_string()))
            .transpose()
    }

    /// Read one component field without a request wrapper. JSON null is
    /// returned as "null"; a missing field or component returns None.
    pub fn script_component_field_json(
        &self,
        id: &str,
        name: &str,
        field: &str,
    ) -> Result<Option<String>, String> {
        if id
            .len()
            .saturating_add(name.len())
            .saturating_add(field.len())
            > MAX_REQUEST_BYTES
        {
            return Err("ECS script request is too large".into());
        }
        let mut output = Vec::with_capacity(32);
        if !self.write_component_field_json(Entity::from_str(id)?, name, field, &mut output)? {
            return Ok(None);
        }
        String::from_utf8(output)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    /// Check a script entity handle without encoding an intermediate request.
    pub fn script_entity_alive(&self, id: &str) -> Result<bool, String> {
        if id.len() > MAX_REQUEST_BYTES {
            return Err("ECS script request is too large".into());
        }
        Ok(self.is_alive(Entity::from_str(id)?))
    }

    /// Check script-visible component presence using the normal adapter rules.
    pub fn script_has_component(&self, id: &str, name: &str) -> Result<bool, String> {
        if id.len().saturating_add(name.len()) > MAX_REQUEST_BYTES {
            return Err("ECS script request is too large".into());
        }
        self.has_component_value(Entity::from_str(id)?, name)
    }

    /// Read a component change with scalar arguments, returning JSON only when
    /// its snapshot changed. This uses the same validation and revision rules
    /// as `get_if_changed` in the JSON protocol.
    pub fn script_component_change_json(
        &self,
        id: &str,
        name: &str,
        revision: Option<&str>,
    ) -> Result<Option<String>, String> {
        let input_bytes = id
            .len()
            .saturating_add(name.len())
            .saturating_add(revision.map_or(0, str::len));
        if input_bytes > MAX_REQUEST_BYTES {
            return Err("ECS script request is too large".into());
        }
        self.read_component_if_changed(Entity::from_str(id)?, name, revision)?
            .map(|change| serde_json::to_string(&change).map_err(|error| error.to_string()))
            .transpose()
    }

    /// Apply one JSON operation and return `{found, value}`. `found` distinguishes a missing
    /// value from JSON null; all entity handles use the same opaque strings as native Lua.
    pub fn apply_script_json(&mut self, request: &str) -> Result<String, String> {
        if request.len() > MAX_REQUEST_BYTES {
            return Err("ECS script request is too large".into());
        }
        if request.starts_with(r#"{"op":"get_if_changed","#) {
            let command: FastGetIfChanged =
                serde_json::from_str(request).map_err(|e| e.to_string())?;
            return script_result(self.read_component_if_changed(
                Entity::from_str(&command.id)?,
                &command.name,
                command.revision.as_deref(),
            )?);
        }
        if request.starts_with(r#"{"op":"get","#) {
            let command: FastComponentRead =
                serde_json::from_str(request).map_err(|e| e.to_string())?;
            return script_component_result(self, Entity::from_str(&command.id)?, &command.name);
        }
        if request.starts_with(r#"{"op":"get_resource","#) {
            let command: FastResourceRead =
                serde_json::from_str(request).map_err(|e| e.to_string())?;
            return script_result(self.get_dynamic_resource(&command.name));
        }
        if request.starts_with(r#"{"op":"drain_next","#) {
            let command: FastDrainNext =
                serde_json::from_str(request).map_err(|e| e.to_string())?;
            return script_result(
                self.drain_next_events(&command.names, command.start)
                    .map(|(index, events)| EventBatch { index, events }),
            );
        }
        let command: ScriptOperation = serde_json::from_str(request).map_err(|e| e.to_string())?;
        use ScriptOperation as S;
        use WorldOperation as O;
        let operation = match command {
            S::Spawn => O::Spawn,
            S::Despawn { id, recursive } => O::Despawn {
                entity: Entity::from_str(&id)?,
                recursive,
            },
            S::IsAlive { id } => return script_result(Some(self.is_alive(Entity::from_str(&id)?))),
            S::Entities => return script_result(Some(ScriptEntities(self))),
            S::Hierarchy => return script_result(Some(ScriptHierarchy(self))),
            S::StructureRevision => {
                return script_result(Some(self.structure_revision().to_string()));
            }
            S::Components { id } => O::Components {
                entity: Entity::from_str(&id)?,
            },
            S::Query { components } => {
                if components.is_empty() {
                    return script_result(Some(ScriptEntities(self)));
                }
                if let [component] = components.as_slice() {
                    return script_single_query_result(self, component.as_ref());
                }
                let names: Vec<&str> = components.iter().map(AsRef::as_ref).collect();
                let entities = self.query_components(&names)?;
                return script_result(Some(ScriptEntityList(&entities)));
            }
            S::Get { id, name } => {
                return script_component_result(self, Entity::from_str(&id)?, &name);
            }
            S::GetField { id, name, field } => {
                return script_component_field_result(self, Entity::from_str(&id)?, &name, &field);
            }
            S::GetIfChanged { id, name, revision } => {
                return script_result(self.read_component_if_changed(
                    Entity::from_str(&id)?,
                    &name,
                    revision.as_deref(),
                )?);
            }
            S::GetMany { id, names } => {
                return script_components_result(self, Entity::from_str(&id)?, &names);
            }
            S::Has { id, name } => {
                return script_result(Some(
                    self.has_component_value(Entity::from_str(&id)?, &name)?,
                ));
            }
            S::Set { id, name, value } => {
                self.write_component_value(Entity::from_str(&id)?, &name, value)?;
                return script_result::<Value>(None);
            }
            S::SetField {
                id,
                name,
                field,
                value,
            } => {
                self.write_component_field(Entity::from_str(&id)?, &name, &field, value)?;
                return script_result::<Value>(None);
            }
            S::SetFields { id, name, fields } => {
                self.write_component_fields(Entity::from_str(&id)?, &name, fields)?;
                return script_result::<Value>(None);
            }
            S::Remove { id, name } => {
                return script_result(self.remove_component_value(Entity::from_str(&id)?, &name)?);
            }
            S::GetResource { name } => return script_result(self.get_dynamic_resource(&name)),
            S::GetResourceField { name, field } => {
                return script_result(
                    self.get_dynamic_resource(&name)
                        .and_then(Value::as_object)
                        .and_then(|object| object.get(field.as_ref())),
                );
            }
            S::SetResource { name, value } => {
                self.try_set_dynamic_resource(&name, value)?;
                return script_result::<Value>(None);
            }
            S::RemoveResource { name } => {
                return script_result(self.remove_dynamic_resource(&name));
            }
            S::SetParent { child, parent } => O::SetParent {
                child: Entity::from_str(&child)?,
                parent: parent.map(|id| Entity::from_str(&id)).transpose()?,
            },
            S::Parent { id } => O::Parent {
                entity: Entity::from_str(&id)?,
            },
            S::Children { id } => O::Children {
                entity: Entity::from_str(&id)?,
            },
            S::Emit { name, value } => {
                self.try_emit_event(&name, value)?;
                return script_result::<Value>(None);
            }
            S::Drain { name } => return script_result(Some(self.drain_events(&name))),
            S::DrainNext { names, start } => {
                return script_result(
                    self.drain_next_events(&names, start)
                        .map(|(index, events)| EventBatch { index, events }),
                );
            }
            S::Snapshot => O::Snapshot,
        };
        let result = self.apply_operation(operation)?;
        let value = match result {
            WorldOutcome::Spawned(id) => Some(json!(id.to_string())),
            WorldOutcome::Bool(value) => Some(json!(value)),
            WorldOutcome::Count(value) => Some(json!(value)),
            WorldOutcome::Value(value) => value,
            WorldOutcome::Names(value) => Some(json!(value)),
            WorldOutcome::Entity(value) => value.map(|id| json!(id.to_string())),
            WorldOutcome::Entities(value) => Some(json!(
                value.iter().map(ToString::to_string).collect::<Vec<_>>()
            )),
            WorldOutcome::Events(value) => Some(json!(value)),
            WorldOutcome::Snapshot(snapshot) => Some(json!({
                "entities": snapshot.entities.into_iter().map(|item| json!({
                    "id": item.entity.to_string(),
                    "parent": item.parent.map(|id| id.to_string()),
                    "components": item.components,
                })).collect::<Vec<_>>(),
                "resources": snapshot.resources,
            })),
            WorldOutcome::Applied => None,
        };
        script_result(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Evaluate a read through the original tagged-enum parser for comparison.
    fn general_scalar_read(world: &World, text: &str) -> Result<String, String> {
        match serde_json::from_str::<ScriptOperation<'_>>(text).map_err(|e| e.to_string())? {
            ScriptOperation::Get { id, name } => {
                script_component_result(world, Entity::from_str(&id)?, &name)
            }
            ScriptOperation::GetResource { name } => {
                script_result(world.get_dynamic_resource(&name))
            }
            _ => Err("not a scalar read".into()),
        }
    }

    #[test]
    fn fast_scalar_reads_match_general_protocol() {
        #[derive(Serialize, Deserialize)]
        struct Position {
            x: f32,
            y: f32,
        }
        let mut world = World::new();
        world
            .register_serde_component::<Position>("Position")
            .unwrap();
        let entity = world.spawn();
        world.insert(entity, Position { x: 1.0, y: -2.5 }).unwrap();
        world
            .set_dynamic(entity, "quoted\"name", json!({"value":null}))
            .unwrap();
        world.set_dynamic_resource("settings", json!({"enabled":true}));
        world.set_dynamic_resource("null", Value::Null);
        let id = entity.to_string();
        let stale = world.spawn();
        assert!(world.despawn(stale));
        let requests = [
            format!(r#"{{"op":"get","id":"{id}","name":"Position"}}"#),
            format!(r#"{{"op":"get","id":"{id}","name":"quoted\"name","extra":[1,null]}}"#),
            format!(r#"{{"op":"get","id":"{id}","name":"missing"}}"#),
            format!(r#"{{"op":"get","id":"{stale}","name":"Position"}}"#),
            r#"{"op":"get","id":"bad","name":"Position"}"#.into(),
            r#"{"op":"get","id":null,"name":"Position"}"#.into(),
            format!(r#"{{"op":"get","id":"{id}"}}"#),
            format!(r#"{{"op":"get","id":"{id}","name":"a","name":"b"}}"#),
            format!(r#"{{"op":"get","id":"{id}","name":"Position","op":"other"}}"#),
            r#"{"op":"get_resource","name":"settings"}"#.into(),
            r#"{"op":"get_resource","name":"null"}"#.into(),
            r#"{"op":"get_resource","name":"missing"}"#.into(),
            r#"{"op":"get_resource","name":"sett\u0069ngs","extra":{"a":[1,null]}}"#.into(),
            r#"{"op":"get_resource","name":null}"#.into(),
            r#"{"op":"get_resource","name":"a","name":"b"}"#.into(),
            r#"{"op":"get_resource","name":"settings","op":"other"}"#.into(),
        ];
        for request in requests {
            let expected = general_scalar_read(&world, &request);
            let actual = world.apply_script_json(&request);
            match (expected, actual) {
                (Ok(expected), Ok(actual)) => assert_eq!(actual, expected, "{request}"),
                (Err(_), Err(_)) => {}
                (expected, actual) => {
                    panic!("different read behavior for {request}: {expected:?} vs {actual:?}")
                }
            }
        }
        // Reordered keys and whitespace take the general path and keep the same wire result.
        let reordered = format!(r#"{{ "name":"Position", "id":"{id}", "op":"get" }}"#);
        assert_eq!(
            world.apply_script_json(&reordered),
            general_scalar_read(&world, &reordered)
        );
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_scalar_read_bridge() {
        use std::{hint::black_box, time::Instant};
        #[derive(Serialize, Deserialize)]
        struct Position {
            position: [f32; 3],
            yaw: f32,
            pitch: f32,
        }
        let mut world = World::new();
        world
            .register_serde_component::<Position>("Position")
            .unwrap();
        let entity = world.spawn();
        world
            .insert(
                entity,
                Position {
                    position: [1.0, 2.0, 3.0],
                    yaw: 0.4,
                    pitch: -0.2,
                },
            )
            .unwrap();
        world
            .set_dynamic(entity, "State", json!({"enabled":true,"amount":1.0}))
            .unwrap();
        world.set_dynamic_resource("settings", json!({"enabled":true,"speed":4.0}));
        for (label, request) in [
            (
                "typed component",
                format!(r#"{{"op":"get","id":"{entity}","name":"Position"}}"#),
            ),
            (
                "dynamic component",
                format!(r#"{{"op":"get","id":"{entity}","name":"State"}}"#),
            ),
            (
                "resource",
                r#"{"op":"get_resource","name":"settings"}"#.to_owned(),
            ),
        ] {
            assert_eq!(
                world.apply_script_json(&request),
                general_scalar_read(&world, &request)
            );
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..9 {
                for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                    let start = Instant::now();
                    for _ in 0..150_000 {
                        if mode == 0 {
                            black_box(general_scalar_read(&world, black_box(&request)).unwrap());
                        } else {
                            black_box(world.apply_script_json(black_box(&request)).unwrap());
                        }
                    }
                    samples[mode].push(start.elapsed().as_nanos() as f64 / 150_000.0);
                }
            }
            samples[0].sort_by(f64::total_cmp);
            samples[1].sort_by(f64::total_cmp);
            println!(
                "{label}: tagged {:.0} ns, direct {:.0} ns",
                samples[0][4], samples[1][4]
            );
        }
    }

    #[test]
    fn fast_change_read_parser_matches_general_protocol() {
        fn general(text: &str) -> Result<(String, String, Option<String>), String> {
            match serde_json::from_str::<ScriptOperation<'_>>(text).map_err(|e| e.to_string())? {
                ScriptOperation::GetIfChanged { id, name, revision } => Ok((
                    id.into_owned(),
                    name.into_owned(),
                    revision.map(Cow::into_owned),
                )),
                _ => Err("wrong operation".into()),
            }
        }
        fn fast(text: &str) -> Result<(String, String, Option<String>), String> {
            let value: FastGetIfChanged<'_> =
                serde_json::from_str(text).map_err(|e| e.to_string())?;
            Ok((
                value.id.into_owned(),
                value.name.into_owned(),
                value.revision.map(Cow::into_owned),
            ))
        }
        for text in [
            r#"{"op":"get_if_changed","id":"1:2.3","name":"PlayerControls"}"#,
            r#"{"op":"get_if_changed","id":"1:2.3","name":"x","revision":null}"#,
            r#"{"op":"get_if_changed","id":"1\u003a2.3","name":"quoted\"name","revision":"r"}"#,
            r#"{"op":"get_if_changed","id":"1:2.3","name":"x","extra":{"a":[1,null]}}"#,
            r#"{"op":"get_if_changed","id":"1:2.3","name":"x","revision":1}"#,
            r#"{"op":"get_if_changed","id":null,"name":"x"}"#,
            r#"{"op":"get_if_changed","id":"1:2.3"}"#,
            r#"{"op":"get_if_changed","id":"1:2.3","name":"x","name":"y"}"#,
            r#"{"op":"get_if_changed","id":"1:2.3","name":"x","revision":"a","revision":"b"}"#,
            r#"{"op":"get_if_changed","id":"1:2.3","name":"x","op":"other"}"#,
        ] {
            assert_eq!(general(text).ok(), fast(text).ok(), "{text}");
        }
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_change_read_parsing() {
        use std::{hint::black_box, time::Instant};
        let text = r#"{"op":"get_if_changed","id":"17:2345.6","name":"PlayerControls","revision":"17:2345.6|14:PlayerControls|a123456"}"#;
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..9 {
            for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let start = Instant::now();
                for _ in 0..200_000 {
                    if mode == 0 {
                        black_box(
                            serde_json::from_str::<ScriptOperation<'_>>(black_box(text)).unwrap(),
                        );
                    } else {
                        black_box(
                            serde_json::from_str::<FastGetIfChanged<'_>>(black_box(text)).unwrap(),
                        );
                    }
                }
                samples[mode].push(start.elapsed().as_nanos() as f64 / 200_000.0);
            }
        }
        samples[0].sort_by(f64::total_cmp);
        samples[1].sort_by(f64::total_cmp);
        println!(
            "change-read parser: general {:.0} ns, direct {:.0} ns",
            samples[0][4], samples[1][4]
        );
    }

    #[test]
    fn fast_and_general_change_reads_match_across_mutations() {
        let mut world = World::new();
        let entity = world.spawn();
        world
            .set_dynamic(entity, "Settings", serde_json::json!({"enabled":true}))
            .unwrap();
        let token = world
            .read_component_if_changed(entity, "Settings", None)
            .unwrap()
            .unwrap()
            .revision
            .unwrap();
        let id = entity.to_string();
        // serde_json maps use sorted keys, so construct the operation-first form explicitly.
        let fast = format!(
            r#"{{"op":"get_if_changed","id":"{}","name":"Settings","revision":"{}"}}"#,
            id, token
        );
        let general = format!(
            r#"{{"id":"{}","name":"Settings","revision":"{}","op":"get_if_changed"}}"#,
            id, token
        );
        assert_eq!(
            world.apply_script_json(&fast).unwrap(),
            world.apply_script_json(&general).unwrap()
        );
        world
            .set_dynamic(entity, "Settings", serde_json::json!({"enabled":false}))
            .unwrap();
        assert_eq!(
            world.apply_script_json(&fast).unwrap(),
            world.apply_script_json(&general).unwrap()
        );
        let invalid_fast = r#"{"op":"get_if_changed","id":"bad","name":"Settings"}"#;
        let invalid_general = r#"{"id":"bad","name":"Settings","op":"get_if_changed"}"#;
        assert!(world.apply_script_json(invalid_fast).is_err());
        assert!(world.apply_script_json(invalid_general).is_err());
    }

    #[test]
    fn scalar_resource_reads_match_json_protocol() {
        fn compare(world: &mut World, op: &str, name: &str, field: Option<&str>) {
            let request = if op == "get_resource" {
                serde_json::json!({"op":op,"name":name})
            } else {
                serde_json::json!({"op":op,"name":name,"field":field.unwrap()})
            };
            let original = world.apply_script_json(&request.to_string());
            let scalar = if op == "get_resource" {
                world.script_resource_value_json(name)
            } else {
                world.script_resource_field_json(name, field.unwrap())
            };
            match (original, scalar) {
                (Ok(original), Ok(scalar)) => {
                    let original: Value = serde_json::from_str(&original).unwrap();
                    let scalar: Option<Value> =
                        scalar.map(|text| serde_json::from_str(&text).unwrap());
                    assert_eq!(original["found"], Value::Bool(scalar.is_some()));
                    assert_eq!(original["value"], scalar.unwrap_or(Value::Null));
                }
                (Err(_), Err(_)) => {}
                other => panic!("resource protocol mismatch: {other:?}"),
            }
        }
        let mut world = World::new();
        world.set_dynamic_resource("null", Value::Null);
        world.set_dynamic_resource("false", Value::Bool(false));
        world.set_dynamic_resource(
            "object",
            serde_json::json!({"nil":null,"__proto__":false,"items":[1,2]}),
        );
        for name in ["null", "false", "object", "missing", ""] {
            compare(&mut world, "get_resource", name, None);
        }
        for field in ["nil", "__proto__", "items", "missing", ""] {
            compare(&mut world, "get_resource_field", "object", Some(field));
        }
        compare(&mut world, "get_resource_field", "null", Some("nil"));
        let oversized = "x".repeat(MAX_REQUEST_BYTES + 1);
        compare(&mut world, "get_resource", &oversized, None);
    }

    #[test]
    fn component_field_reads_match_json_protocol() {
        fn compare(world: &mut World, id: &str, name: &str, field: &str) {
            let request =
                serde_json::json!({"op":"get_field", "id":id, "name":name, "field":field});
            let json = world.apply_script_json(&request.to_string());
            let direct = world.script_component_field_json(id, name, field);
            match (json, direct) {
                (Ok(json), Ok(direct)) => {
                    let json: Value = serde_json::from_str(&json).unwrap();
                    let direct = direct.map(|text| serde_json::from_str::<Value>(&text).unwrap());
                    assert_eq!(json["found"], direct.is_some());
                    assert_eq!(json["value"], direct.unwrap_or(Value::Null));
                }
                (Err(_), Err(_)) => {}
                other => panic!("field protocol mismatch: {other:?}"),
            }
        }
        let mut world = World::new();
        let entity = world.spawn();
        let id = entity.to_string();
        world
            .set_dynamic(
                entity,
                "café",
                serde_json::json!({
                    "nil":null, "flag":false, "array":[1,2], "__proto__":1, "quote\"":7
                }),
            )
            .unwrap();
        world
            .set_dynamic(entity, "array", serde_json::json!([1, 2]))
            .unwrap();
        for field in [
            "nil",
            "flag",
            "array",
            "__proto__",
            "quote\"",
            "missing",
            "",
        ] {
            compare(&mut world, &id, "café", field);
        }
        compare(&mut world, &id, "array", "0");
        compare(&mut world, &id, "missing", "nil");
        compare(&mut world, &id, "", "nil");
        compare(&mut world, "bad", "café", "nil");
        let foreign = World::new().spawn().to_string();
        compare(&mut world, &foreign, "café", "nil");
        world.despawn(entity);
        compare(&mut world, &id, "café", "nil");
        compare(
            &mut world,
            &"x".repeat(MAX_REQUEST_BYTES + 1),
            "café",
            "nil",
        );
    }

    #[test]
    fn scalar_presence_reads_match_json_protocol() {
        fn compare(world: &mut World, id: &str, name: &str) {
            for op in ["is_alive", "has"] {
                let request = if op == "is_alive" {
                    serde_json::json!({"op":op, "id":id})
                } else {
                    serde_json::json!({"op":op, "id":id, "name":name})
                };
                let original = world.apply_script_json(&request.to_string());
                let scalar = if op == "is_alive" {
                    world.script_entity_alive(id)
                } else {
                    world.script_has_component(id, name)
                };
                match (original, scalar) {
                    (Ok(original), Ok(scalar)) => {
                        let original: Value = serde_json::from_str(&original).unwrap();
                        assert_eq!(original["found"], true);
                        assert_eq!(original["value"], scalar);
                    }
                    (Err(_), Err(_)) => {}
                    other => panic!("presence protocol mismatch: {other:?}"),
                }
            }
        }
        let mut world = World::new();
        let entity = world.spawn();
        let id = entity.to_string();
        world.set_dynamic(entity, "café", Value::Null).unwrap();
        for name in ["café", "Missing", "", " bad "] {
            compare(&mut world, &id, name);
        }
        compare(&mut world, "bad", "café");
        let foreign = World::new().spawn().to_string();
        compare(&mut world, &foreign, "café");
        world.despawn(entity);
        compare(&mut world, &id, "café");
        let oversized = "x".repeat(MAX_REQUEST_BYTES + 1);
        compare(&mut world, &oversized, "café");
    }

    #[test]
    fn scalar_change_read_matches_json_protocol_across_mutations() {
        fn compare(world: &mut World, id: &str, name: &str, revision: Option<&str>) {
            let request = serde_json::json!({"op":"get_if_changed", "id":id, "name":name, "revision":revision});
            let original = world.apply_script_json(&request.to_string());
            let scalar = world.script_component_change_json(id, name, revision);
            match (original, scalar) {
                (Ok(original), Ok(scalar)) => {
                    let original: Value = serde_json::from_str(&original).unwrap();
                    let scalar: Option<Value> =
                        scalar.map(|text| serde_json::from_str(&text).unwrap());
                    assert_eq!(original["found"], Value::Bool(scalar.is_some()));
                    assert_eq!(original["value"], scalar.unwrap_or(Value::Null));
                }
                (Err(_), Err(_)) => {}
                other => panic!("protocol mismatch: {other:?}"),
            }
        }
        let mut world = World::new();
        world.register_serde_component::<u32>("Untracked").unwrap();
        let entity = world.spawn();
        let id = entity.to_string();
        world.insert(entity, 42_u32).unwrap();
        world.set_dynamic(entity, "café", Value::Null).unwrap();
        let token = world
            .read_component_if_changed(entity, "café", None)
            .unwrap()
            .unwrap()
            .revision
            .unwrap();
        for name in ["café", "Untracked", "Missing"] {
            for revision in [None, Some(token.as_str()), Some("wrong|token")] {
                compare(&mut world, &id, name, revision);
            }
        }
        world
            .set_dynamic(entity, "café", serde_json::json!({"x":1}))
            .unwrap();
        compare(&mut world, &id, "café", Some(&token));
        world.remove_dynamic(entity, "café");
        compare(&mut world, &id, "café", Some(&token));
        compare(&mut world, "bad", "café", None);
        compare(&mut world, &id, "", None);
        let oversized = "x".repeat(MAX_REQUEST_BYTES + 1);
        compare(&mut world, &id, "café", Some(&oversized));
        world.despawn(entity);
        compare(&mut world, &id, "café", Some(&token));
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_change_read_bridge() {
        use std::{hint::black_box, time::Instant};
        let mut world = World::new();
        let entity = world.spawn();
        world
            .set_dynamic(entity, "Settings", serde_json::json!({"enabled":true}))
            .unwrap();
        let token = world
            .read_component_if_changed(entity, "Settings", None)
            .unwrap()
            .unwrap()
            .revision
            .unwrap();
        let fast = format!(
            r#"{{"op":"get_if_changed","id":"{}","name":"Settings","revision":"{}"}}"#,
            entity, token
        );
        let general = format!(
            r#"{{"id":"{}","name":"Settings","revision":"{}","op":"get_if_changed"}}"#,
            entity, token
        );
        assert_eq!(
            world.apply_script_json(&fast).unwrap(),
            world.apply_script_json(&general).unwrap()
        );
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..9 {
            for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let text = if mode == 0 { &general } else { &fast };
                let start = Instant::now();
                for _ in 0..200_000 {
                    black_box(world.apply_script_json(black_box(text)).unwrap());
                }
                samples[mode].push(start.elapsed().as_nanos() as f64 / 200_000.0);
            }
        }
        samples[0].sort_by(f64::total_cmp);
        samples[1].sort_by(f64::total_cmp);
        println!(
            "change-read bridge: general {:.0} ns, direct {:.0} ns",
            samples[0][4], samples[1][4]
        );
    }

    #[test]
    fn fast_drain_parser_matches_general_protocol_for_valid_and_invalid_requests() {
        fn general(text: &str) -> Result<(Vec<String>, usize), String> {
            match serde_json::from_str::<ScriptOperation<'_>>(text).map_err(|e| e.to_string())? {
                ScriptOperation::DrainNext { names, start } => Ok((
                    names.into_iter().map(|name| name.0.into_owned()).collect(),
                    start,
                )),
                _ => Err("wrong operation".into()),
            }
        }
        fn fast(text: &str) -> Result<(Vec<String>, usize), String> {
            let value: FastDrainNext<'_> = serde_json::from_str(text).map_err(|e| e.to_string())?;
            Ok((
                value
                    .names
                    .into_iter()
                    .map(|name| name.0.into_owned())
                    .collect(),
                value.start,
            ))
        }
        for text in [
            r#"{"op":"drain_next","names":[]}"#,
            r#"{"op":"drain_next","names":["a","b"],"start":1}"#,
            r#"{"op":"drain_next","names":["quoted\"name","\u00e9"],"start":0,"extra":{"x":[1,null]}}"#,
            r#"{"op":"drain_next","names":["a"],"start":999999}"#,
            r#"{"op":"drain_next","names":["a"],"start":-1}"#,
            r#"{"op":"drain_next","names":["a"],"start":null}"#,
            r#"{"op":"drain_next","names":[1]}"#,
            r#"{"op":"drain_next","names":null}"#,
            r#"{"op":"drain_next","start":0}"#,
            r#"{"op":"drain_next","names":[],"names":[]}"#,
            r#"{"op":"drain_next","names":[],"start":0,"start":1}"#,
            r#"{"op":"drain_next","names":[],"op":"other"}"#,
            r#"{"op":"drain_next","names":[],"extra":[}"#,
        ] {
            assert_eq!(general(text).ok(), fast(text).ok(), "{text}");
        }
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_drain_next_parsing() {
        use std::{hint::black_box, time::Instant};
        let text = r#"{"op":"drain_next","names":["input.key","input.mouse_delta","input.mouse_button","input.reset","ui.action","editor.entity_selected","physics.ready","physics.ground_result","physics.clearance_result","physics.trace_result","physics.motion_resolved","physics.motion_error","physics.collision","physics.error","weapon.trigger","weapon.aim","weapon.reload","weapon.equip","weapon.mode","weapon.hit","weapon.die","weapon.posture"],"start":0}"#;
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..9 {
            for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let start = Instant::now();
                for _ in 0..100_000 {
                    if mode == 0 {
                        black_box(
                            serde_json::from_str::<ScriptOperation<'_>>(black_box(text)).unwrap(),
                        );
                    } else {
                        black_box(
                            serde_json::from_str::<FastDrainNext<'_>>(black_box(text)).unwrap(),
                        );
                    }
                }
                samples[mode].push(start.elapsed().as_nanos() as f64 / 100_000.0);
            }
        }
        samples[0].sort_by(f64::total_cmp);
        samples[1].sort_by(f64::total_cmp);
        println!(
            "drain-next parser: general {:.0} ns, direct {:.0} ns",
            samples[0][4], samples[1][4]
        );
    }

    #[test]
    fn fast_and_general_drain_paths_preserve_order_and_later_events() {
        let fast = r#"{"op":"drain_next","names":["early","hit","later"],"start":0}"#;
        let general = r#"{"names":["early","hit","later"],"start":0,"op":"drain_next"}"#;
        let mut a = World::new();
        let mut b = World::new();
        for world in [&mut a, &mut b] {
            world.emit_event("hit", serde_json::json!(1));
            world.emit_event("hit", serde_json::json!(2));
            world.emit_event("later", serde_json::json!(3));
        }
        assert_eq!(
            a.apply_script_json(fast).unwrap(),
            b.apply_script_json(general).unwrap()
        );
        assert_eq!(a.drain_events("later"), b.drain_events("later"));
        assert_eq!(
            a.apply_script_json(fast).unwrap(),
            b.apply_script_json(general).unwrap()
        );
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_drain_next_bridge() {
        use std::{hint::black_box, time::Instant};
        let names = [
            "input.key",
            "input.mouse_delta",
            "input.mouse_button",
            "input.reset",
            "ui.action",
            "editor.entity_selected",
            "physics.ready",
            "physics.ground_result",
            "physics.clearance_result",
            "physics.trace_result",
            "physics.motion_resolved",
            "physics.motion_error",
            "physics.collision",
            "physics.error",
            "weapon.trigger",
            "weapon.aim",
            "weapon.reload",
            "weapon.equip",
            "weapon.mode",
            "weapon.hit",
            "weapon.die",
            "weapon.posture",
        ];
        let names_json = serde_json::to_string(&names).unwrap();
        let fast = format!(r#"{{"op":"drain_next","names":{names_json},"start":0}}"#);
        let general = format!(r#"{{"names":{names_json},"start":0,"op":"drain_next"}}"#);
        let mut world = World::new();
        assert_eq!(
            world.apply_script_json(&fast).unwrap(),
            world.apply_script_json(&general).unwrap()
        );
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..9 {
            for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let request = if mode == 0 { &general } else { &fast };
                let start = Instant::now();
                for _ in 0..100_000 {
                    black_box(world.apply_script_json(black_box(request)).unwrap());
                }
                samples[mode].push(start.elapsed().as_nanos() as f64 / 100_000.0);
            }
        }
        samples[0].sort_by(f64::total_cmp);
        samples[1].sort_by(f64::total_cmp);
        println!(
            "drain-next bridge: general {:.0} ns, direct {:.0} ns",
            samples[0][4], samples[1][4]
        );
    }

    #[test]
    fn streamed_single_query_matches_allocated_query_json() {
        let mut world = World::new();
        world.register_serde_component::<u32>("Typed").unwrap();
        for index in 0..1536 {
            let entity = world.spawn();
            if index % 2 == 0 {
                world.set_dynamic(entity, "Marker", Value::Null).unwrap();
            }
            if index % 3 == 0 {
                world.insert(entity, index as u32).unwrap();
            }
        }
        for name in ["Marker", "Typed", "Missing"] {
            let expected = world.query_components(&[name]).unwrap();
            let reference = script_result(Some(ScriptEntityList(&expected))).unwrap();
            assert_eq!(script_single_query_result(&world, name).unwrap(), reference);
        }
        assert!(script_single_query_result(&world, "").is_err());
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_streamed_single_query() {
        use std::{hint::black_box, time::Instant};
        for size in [1usize, 1000, 10000] {
            let mut world = World::new();
            for _ in 0..size {
                let entity = world.spawn();
                world.set_dynamic(entity, "Marker", Value::Null).unwrap();
            }
            let iterations = if size == 1 {
                100_000
            } else if size == 1000 {
                1000
            } else {
                100
            };
            let mut samples = [Vec::new(), Vec::new()];
            for round in 0..9 {
                for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                    let start = Instant::now();
                    for _ in 0..iterations {
                        let result = if mode == 0 {
                            let names = vec![black_box("Marker")];
                            let entities = world.query_components(&names).unwrap();
                            script_result(Some(ScriptEntityList(&entities))).unwrap()
                        } else {
                            script_single_query_result(black_box(&world), black_box("Marker"))
                                .unwrap()
                        };
                        black_box(result);
                    }
                    samples[mode].push(start.elapsed().as_nanos() as f64 / iterations as f64);
                }
            }
            samples[0].sort_by(f64::total_cmp);
            samples[1].sort_by(f64::total_cmp);
            println!(
                "entities={size} allocated_ns={:.0} streamed_ns={:.0}",
                samples[0][4], samples[1][4]
            );
        }
    }

    #[test]
    fn empty_script_results_match_serialization_and_keep_present_null_distinct() {
        let reference = serde_json::to_string(&ScriptResult::<Value> {
            found: false,
            value: None,
        })
        .unwrap();
        assert_eq!(script_result::<Value>(None).unwrap(), reference);
        assert_eq!(
            script_result(Some(Value::Null)).unwrap(),
            r#"{"found":true,"value":null}"#
        );
        assert_eq!(
            script_result(Some(false)).unwrap(),
            r#"{"found":true,"value":false}"#
        );
    }

    #[test]
    #[ignore = "manual CPU microbenchmark"]
    fn benchmark_empty_script_result() {
        use std::{hint::black_box, time::Instant};
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..11 {
            for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let start = Instant::now();
                for _ in 0..500_000 {
                    let value = if mode == 0 {
                        serde_json::to_string(&ScriptResult::<Value> {
                            found: false,
                            value: None,
                        })
                        .unwrap()
                    } else {
                        script_result::<Value>(None).unwrap()
                    };
                    black_box(value);
                }
                samples[mode].push(start.elapsed().as_nanos() as f64 / 500_000.0);
            }
        }
        samples[0].sort_by(f64::total_cmp);
        samples[1].sort_by(f64::total_cmp);
        println!(
            "empty JSON response: serialized {:.1} ns, constant {:.1} ns",
            samples[0][5], samples[1][5]
        );
    }

    #[test]
    fn request_names_borrow_when_possible_and_support_escaped_text() {
        let request =
            json!({"op":"drain_next","names":["plain","quoted\"name"],"start":0}).to_string();
        let operation: ScriptOperation<'_> = serde_json::from_str(&request).unwrap();
        match operation {
            ScriptOperation::DrainNext { names, .. } => {
                assert!(matches!(names[0].0, Cow::Borrowed("plain")));
                assert!(matches!(&names[1].0, Cow::Owned(name) if name == "quoted\"name"));
            }
            _ => panic!("expected ordered event drain"),
        }

        let mut world = World::new();
        let entity = world.spawn();
        let name = "quoted\"component";
        world
            .set_dynamic(entity, name, json!({"text":"works"}))
            .unwrap();
        let request = json!({"op":"get","id":entity.to_string(),"name":name});
        let response: Value =
            serde_json::from_str(&world.apply_script_json(&request.to_string()).unwrap()).unwrap();
        assert_eq!(response, json!({"found":true,"value":{"text":"works"}}));

        let set = json!({"op":"set","id":entity.to_string(),"name":name,"value":null});
        let result: Value =
            serde_json::from_str(&world.apply_script_json(&set.to_string()).unwrap()).unwrap();
        assert_eq!(result, json!({"found":false,"value":null}));
        assert_eq!(world.get_dynamic(entity, name), Some(&Value::Null));
        let remove = json!({"op":"remove","id":entity.to_string(),"name":name});
        let result: Value =
            serde_json::from_str(&world.apply_script_json(&remove.to_string()).unwrap()).unwrap();
        assert_eq!(result, json!({"found":true,"value":null}));
        let resource = "quoted\"resource";
        world
            .apply_script_json(&json!({"op":"set_resource","name":resource,"value":7}).to_string())
            .unwrap();
        assert_eq!(world.get_dynamic_resource(resource), Some(&json!(7)));
        world
            .apply_script_json(&json!({"op":"remove_resource","name":resource}).to_string())
            .unwrap();
        assert!(world.get_dynamic_resource(resource).is_none());

        let channel = "quoted\"channel";
        world
            .apply_script_json(&json!({"op":"emit","name":channel,"value":null}).to_string())
            .unwrap();
        let request = json!({"op":"drain_next","names":["other",channel],"start":0});
        let response: Value =
            serde_json::from_str(&world.apply_script_json(&request.to_string()).unwrap()).unwrap();
        assert_eq!(
            response,
            json!({"found":true,"value":{"index":1,"events":[null]}})
        );
    }

    #[test]
    fn json_bridge_uses_real_world_operations_and_preserves_null_and_handles() {
        let mut world = World::new();
        let run = |world: &mut World, value: Value| -> Value {
            serde_json::from_str(&world.apply_script_json(&value.to_string()).unwrap()).unwrap()
        };
        let id = run(&mut world, json!({"op":"spawn"}))["value"]
            .as_str()
            .unwrap()
            .to_owned();
        run(
            &mut world,
            json!({"op":"set", "id":id, "name":"Health", "value":{"hp":10}}),
        );
        assert_eq!(
            run(&mut world, json!({"op":"get", "id":id, "name":"Health"}))["value"]["hp"],
            10
        );
        run(
            &mut world,
            json!({"op":"set_resource", "name":"nil-value", "value":null}),
        );
        assert_eq!(
            run(&mut world, json!({"op":"get_resource", "name":"nil-value"})),
            json!({"found":true,"value":null})
        );
        assert_eq!(
            run(&mut world, json!({"op":"get_resource", "name":"missing"}))["found"],
            false
        );
        run(
            &mut world,
            json!({"op":"set_resource", "name":"bindings", "value":{"player":id,"optional":null}}),
        );
        assert_eq!(
            run(
                &mut world,
                json!({"op":"get_resource_field","name":"bindings","field":"player"})
            )["value"],
            id
        );
        assert_eq!(
            run(
                &mut world,
                json!({"op":"get_resource_field","name":"bindings","field":"optional"})
            ),
            json!({"found":true,"value":null})
        );
        assert_eq!(
            run(
                &mut world,
                json!({"op":"get_resource_field","name":"bindings","field":"missing"})
            )["found"],
            false
        );
        run(
            &mut world,
            json!({"op":"emit", "name":"input.key", "value":{"key":"Escape"}}),
        );
        assert_eq!(
            run(&mut world, json!({"op":"drain", "name":"input.key"}))["value"][0]["key"],
            "Escape"
        );
        assert_eq!(run(&mut world, json!({"op":"entities"}))["value"][0], id);
        assert!(
            world
                .apply_script_json(&json!({"op":"set","id":"bad","name":"x","value":1}).to_string())
                .is_err()
        );
    }

    #[test]
    fn apply_script_json_enforces_resource_event_and_payload_limits() {
        use crate::{
            MAX_DYNAMIC_RESOURCES, MAX_EVENT_CHANNELS, MAX_EVENTS_PER_CHANNEL,
            MAX_WORLD_PAYLOAD_BYTES,
        };

        // Resource count ceiling.
        let mut world = World::new();
        for i in 0..MAX_DYNAMIC_RESOURCES {
            let req = json!({"op": "set_resource", "name": format!("r{i}"), "value": null});
            world.apply_script_json(&req.to_string()).unwrap();
        }
        let overflow_res = json!({"op": "set_resource", "name": "overflow", "value": null});
        assert!(
            world
                .apply_script_json(&overflow_res.to_string())
                .unwrap_err()
                .contains("dynamic resource limit")
        );

        // Event per-channel queue ceiling.
        let mut world = World::new();
        let emit_req = json!({"op": "emit", "name": "ch", "value": null}).to_string();
        for _ in 0..MAX_EVENTS_PER_CHANNEL {
            world.apply_script_json(&emit_req).unwrap();
        }
        assert!(
            world
                .apply_script_json(&emit_req)
                .unwrap_err()
                .contains("event queue limit")
        );

        // Event channel count ceiling.
        let mut world = World::new();
        for i in 0..MAX_EVENT_CHANNELS {
            let req = json!({"op": "emit", "name": format!("ch{i}"), "value": null});
            world.apply_script_json(&req.to_string()).unwrap();
        }
        let overflow_ch = json!({"op": "emit", "name": "ch_overflow", "value": null});
        assert!(
            world
                .apply_script_json(&overflow_ch.to_string())
                .unwrap_err()
                .contains("event channel limit")
        );

        // Cumulative world payload ceiling via set_resource and emit.
        let mut world = World::new();
        let chunk = "x".repeat(512 * 1024);
        let limit_chunks = MAX_WORLD_PAYLOAD_BYTES / (512 * 1024);
        let mut accepted = 0usize;
        for i in 0..=limit_chunks {
            let req = json!({"op": "set_resource", "name": format!("big_{i}"), "value": chunk});
            if world.apply_script_json(&req.to_string()).is_ok() {
                accepted += 1;
            } else {
                break;
            }
        }
        assert!(accepted > 0 && accepted <= limit_chunks);
        let extra_res = json!({"op": "set_resource", "name": "big_extra", "value": chunk});
        assert!(
            world
                .apply_script_json(&extra_res.to_string())
                .unwrap_err()
                .contains("payload memory limit")
        );
        let extra_emit = json!({"op": "emit", "name": "big_ev", "value": chunk});
        assert!(
            world
                .apply_script_json(&extra_emit.to_string())
                .unwrap_err()
                .contains("payload memory limit")
        );
    }
}
