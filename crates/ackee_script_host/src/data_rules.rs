//! Rules declared in data (ADR 0159): a scene's rules file, each rule checked against the loaded
//! modules and handed to the schedule as a system that calls a function by name.
//!
//! A rule's function is a module's own (`module.name`, the table ABI 1.59 added) or a component's
//! (`Type.name`, in any language: a visual script's functions are its component's). Rules run on
//! the main thread, alone. They are checked again whenever a module comes, goes or reloads, and
//! a rule that does not fit what is loaded does not run; its problem is logged and listed.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ackee_ecs::{Access, ComponentId, Entity, ExternalBody, ExternalSystem, World};
use ackee_reflect::{FunctionDesc, PropertyValue, TypeDesc};
use ackee_scene::rules_file::{LABEL_PREFIX, RuleDesc, RuleTrigger, RulesFile};
use ackee_script_api::*;

use crate::ScriptHost;
use crate::api::HostState;
use crate::api_events::RuleDelta;
use crate::host_data::stage_name;
use crate::systems::{Fired, SystemRun, TriggerState, stage_delta};

/// A function rules can call, for the editor and the MCP server.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleFunction {
    /// As a rule's `call` names it: `module.function` or `module.Type.function`.
    pub name: String,
    pub desc: FunctionDesc,
    /// The component it belongs to, if it is not a module's own.
    pub component: Option<String>,
}

/// One rule of the scene's rules file as it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct DataRuleStatus {
    pub desc: RuleDesc,
    /// Why it does not run, if it does not.
    pub problem: Option<String>,
    /// The functions called since it was loaded.
    pub calls: u64,
}

/// A module's own function (ABI 1.59).
#[derive(Clone)]
pub(crate) struct ModuleFunction {
    pub(crate) module: usize,
    pub(crate) desc: FunctionDesc,
    pub(crate) invoke: AckeeInvokeFn,
    pub(crate) abi_minor: u32,
}

/// The scene's rules file, loaded.
#[derive(Default)]
pub(crate) struct DataRules {
    /// Its path, for messages.
    file: String,
    rules: Vec<LoadedRule>,
}

struct LoadedRule {
    desc: RuleDesc,
    problem: Option<String>,
    /// Kept when the rules are checked again, so nothing fires it twice.
    trigger: Option<Arc<Mutex<TriggerState>>>,
    calls: Arc<AtomicU64>,
}

/// What a rule calls.
enum Target {
    /// A module's own function, by qualified name: looked up at each run, since a module may
    /// have gone by then.
    Module(String),
    /// A function of a component, called on each entity the rule is for.
    Component { ty: String, function: String },
}

/// A rule checked against what is loaded: what its system's body holds.
struct ReadyRule {
    label: String,
    stage: u32,
    trigger: Arc<Mutex<TriggerState>>,
    with: Vec<ComponentId>,
    without: Vec<ComponentId>,
    target: Target,
    args: Vec<PropertyValue>,
    calls: Arc<AtomicU64>,
    warned: std::sync::atomic::AtomicBool,
}

impl ReadyRule {
    fn is_for(&self, world: &World, entity: Entity) -> bool {
        world.is_alive(entity)
            && self.with.iter().all(|&id| world.has_by_id(entity, id))
            && !self.without.iter().any(|&id| world.has_by_id(entity, id))
    }

    fn matching(&self, world: &World) -> Vec<Entity> {
        let Some(&first) = self.with.first() else {
            return Vec::new();
        };
        let mut entities = world.entities_with(first);
        entities.retain(|&e| self.is_for(world, e));
        entities
    }

    /// The calls this run makes: the entity each is for, and the event behind it.
    fn plan(&self, world: &World, fired: Option<Vec<Fired>>) -> Vec<(Option<Entity>, Vec<Fired>)> {
        let filtered = !self.with.is_empty();
        let Some(fired) = fired else {
            return match filtered {
                true => self
                    .matching(world)
                    .into_iter()
                    .map(|e| (Some(e), Vec::new()))
                    .collect(),
                false => vec![(None, Vec::new())],
            };
        };
        let mut calls = Vec::new();
        for event in fired {
            let entity = (event.entity != AckeeEntity::default())
                .then(|| crate::from_abi_entity(event.entity));
            match (entity, filtered) {
                (Some(entity), true) if !self.is_for(world, entity) => {}
                (None, true) => calls.extend(
                    self.matching(world)
                        .into_iter()
                        .map(|e| (Some(e), vec![event.clone()])),
                ),
                (entity, _) => calls.push((entity, vec![event])),
            }
        }
        calls
    }

    fn run(&self, host: &mut ScriptHost, world: &mut World) {
        let polled = self
            .trigger
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .poll_exclusive(world);
        let Some(fired) = polled else {
            return;
        };
        world.insert_resource(RuleDelta(stage_delta(world, self.stage)));
        for (entity, events) in self.plan(world, fired) {
            // An earlier call may have despawned it, or taken what the rule asks for.
            if let Some(entity) = entity
                && !self.with.is_empty()
                && !self.is_for(world, entity)
            {
                continue;
            }
            let result = match (&self.target, entity) {
                (Target::Module(name), entity) => {
                    host.call_module_function(world, &self.label, name, entity, &self.args, &events)
                }
                (Target::Component { ty, function }, Some(entity)) => host
                    .call_function(world, entity, ty, function, &self.args)
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                (Target::Component { .. }, None) => Ok(()),
            };
            self.calls.fetch_add(1, Ordering::Relaxed);
            if let Err(error) = result
                && !self.warned.swap(true, Ordering::Relaxed)
            {
                ackee_core::log::error!(target: "script", rule = %self.label, %error, "a rule's call failed");
            }
        }
        world.remove_resource::<RuleDelta>();
    }
}

impl ScriptHost {
    /// Loads a scene's rules in place of any there are; `file` is the path messages name.
    pub fn set_data_rules(&mut self, world: &mut World, file: &str, rules: &RulesFile) {
        self.data_rules = DataRules {
            file: file.to_owned(),
            rules: rules
                .rules
                .iter()
                .map(|desc| LoadedRule {
                    desc: desc.clone(),
                    problem: None,
                    trigger: None,
                    calls: Arc::default(),
                })
                .collect(),
        };
        self.publish_systems(world);
    }

    /// Takes the scene's rules out again.
    pub fn clear_data_rules(&mut self, world: &mut World) {
        if !self.data_rules.rules.is_empty() {
            self.data_rules = DataRules::default();
            self.publish_systems(world);
        }
    }

    /// The scene's rules, in the file's order.
    pub fn data_rules(&self) -> Vec<DataRuleStatus> {
        self.data_rules
            .rules
            .iter()
            .map(|rule| DataRuleStatus {
                desc: rule.desc.clone(),
                problem: rule.problem.clone(),
                calls: rule.calls.load(Ordering::Relaxed),
            })
            .collect()
    }

    /// Why each of `rules` would not run with what is loaded, or `None` for one that would: a
    /// check before the file is saved.
    pub fn check_data_rules(&self, world: &mut World, rules: &RulesFile) -> Vec<Option<String>> {
        rules
            .rules
            .iter()
            .map(|desc| {
                self.resolve_rule(world, desc, &rules.rules, None, Arc::default())
                    .err()
            })
            .collect()
    }

    /// Every function a rule can call, by name.
    pub fn rule_functions(&self) -> Vec<RuleFunction> {
        let mut out: Vec<RuleFunction> = self
            .module_functions
            .iter()
            .map(|(name, f)| RuleFunction {
                name: name.clone(),
                desc: f.desc.clone(),
                component: None,
            })
            .collect();
        for ty in self.type_names() {
            for desc in self.functions(&ty) {
                out.push(RuleFunction {
                    name: format!("{ty}.{}", desc.name),
                    desc,
                    component: Some(ty.clone()),
                });
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Registers a module's own functions. The names of one module are unique (checked at load).
    pub(crate) fn register_functions(
        &mut self,
        module_index: usize,
        module_name: &str,
        functions: &[(FunctionDesc, AckeeInvokeFn)],
        abi_minor: u32,
    ) {
        for (desc, invoke) in functions {
            self.module_functions.insert(
                format!("{module_name}.{}", desc.name),
                ModuleFunction {
                    module: module_index,
                    desc: desc.clone(),
                    invoke: *invoke,
                    abi_minor,
                },
            );
        }
    }

    /// Forgets a module's functions, before its code goes.
    pub(crate) fn end_functions(&mut self, module_index: usize) {
        self.module_functions
            .retain(|_, f| f.module != module_index);
    }

    /// Checks every rule against what is loaded and makes the systems of those that fit.
    pub(crate) fn data_rule_systems(&mut self, world: &mut World) -> Vec<ExternalSystem> {
        let mut rules = std::mem::take(&mut self.data_rules);
        let siblings: Vec<RuleDesc> = rules.rules.iter().map(|r| r.desc.clone()).collect();
        let mut systems: Vec<ExternalSystem> = Vec::new();
        for rule in &mut rules.rules {
            let label = rule.desc.label();
            let taken = self.systems.iter().any(|s| s.label == label)
                || systems.iter().any(|s| s.label == label);
            let resolved = match taken {
                true => Err(format!("another rule is called `{label}`")),
                false => self.resolve_rule(
                    world,
                    &rule.desc,
                    &siblings,
                    rule.trigger.clone(),
                    rule.calls.clone(),
                ),
            };
            match resolved {
                Ok(ready) => {
                    rule.problem = None;
                    rule.trigger = Some(ready.trigger.clone());
                    systems.push(rule_system(&rule.desc, ready));
                }
                Err(problem) => {
                    if rule.problem.as_ref() != Some(&problem) {
                        ackee_core::log::error!(
                            target: "script",
                            file = %rules.file,
                            rule = %rule.desc.name,
                            %problem,
                            "a rule does not run"
                        );
                    }
                    rule.problem = Some(problem);
                }
            }
        }
        self.data_rules = rules;
        systems
    }

    fn resolve_rule(
        &self,
        world: &mut World,
        desc: &RuleDesc,
        siblings: &[RuleDesc],
        before: Option<Arc<Mutex<TriggerState>>>,
        calls: Arc<AtomicU64>,
    ) -> Result<ReadyRule, String> {
        let (target, function) = self.rule_target(&desc.call)?;
        let args = rule_args(&function, &desc.call, &desc.params)?;
        let mut component = |name: &String| {
            self.resolve_component(world, "", name)
                .map_err(|_| format!("it names `{name}`, which is no component"))
        };
        let mut with: Vec<ComponentId> = desc
            .with
            .iter()
            .map(&mut component)
            .collect::<Result<_, _>>()?;
        let without: Vec<ComponentId> = desc
            .without
            .iter()
            .map(&mut component)
            .collect::<Result<_, _>>()?;
        // A component's function is for the entities that have the component.
        if let Target::Component { ty, .. } = &target
            && let Some(id) = self.component_id(ty)
            && !with.contains(&id)
        {
            with.push(id);
        }
        if with.is_empty() && !without.is_empty() {
            return Err("`without` needs a `with` to say which entities it narrows".into());
        }
        let stage = desc.stage.index();
        for label in desc.before.iter().chain(&desc.after) {
            // The engine's labels are known once the schedule has recorded them; until then an
            // unknown one is left for it to warn about.
            let engines = world
                .resource::<ackee_ecs::ExternalSystems>()
                .is_none_or(|external| {
                    !external.knows_labels() || external.labels(stage).contains(label)
                });
            let known = match label.starts_with(LABEL_PREFIX) {
                true => siblings
                    .iter()
                    .any(|r| r.stage == desc.stage && r.label() == *label),
                false => {
                    engines
                        || self
                            .systems
                            .iter()
                            .any(|s| s.stage == stage && s.label == *label)
                }
            };
            if !known {
                return Err(format!(
                    "its order names `{label}`, which is no rule in {}",
                    stage_name(stage)
                ));
            }
        }
        let trigger = match &desc.on {
            RuleTrigger::EveryRun => (ACKEE_TRIGGER_EVERY_RUN, String::new()),
            RuleTrigger::Event(name) => (ACKEE_TRIGGER_ON_EVENT, name.clone()),
            RuleTrigger::Changed(name) => (ACKEE_TRIGGER_ON_CHANGED, name.clone()),
            RuleTrigger::Added(name) => (ACKEE_TRIGGER_ON_ADDED, name.clone()),
            RuleTrigger::Removed(name) => (ACKEE_TRIGGER_ON_REMOVED, name.clone()),
        };
        if trigger.0 != ACKEE_TRIGGER_EVERY_RUN && trigger.1.is_empty() {
            return Err("its trigger names nothing".into());
        }
        let (resolved, _) = self.resolve_trigger(world, "", &trigger)?;
        let state = TriggerState::new(resolved, world.event_cursor());
        let trigger = match before {
            Some(before) => {
                before
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .become_like(state);
                before
            }
            None => Arc::new(Mutex::new(state)),
        };
        Ok(ReadyRule {
            label: desc.label(),
            stage: stage as u32,
            trigger,
            with,
            without,
            target,
            args,
            calls,
            warned: Default::default(),
        })
    }

    /// What `call` names, and its description.
    fn rule_target(&self, call: &str) -> Result<(Target, FunctionDesc), String> {
        if let Some(function) = self.module_functions.get(call) {
            return Ok((Target::Module(call.to_owned()), function.desc.clone()));
        }
        let none = || format!("it calls `{call}`, which no loaded module has");
        let (ty, function) = call.rsplit_once('.').ok_or_else(none)?;
        let ty = self.resolve_type(ty).map_err(|_| none())?;
        let desc = self
            .functions(&ty)
            .into_iter()
            .find(|f| f.name == function)
            .ok_or_else(|| format!("it calls `{call}`, and `{ty}` has no such function"))?;
        Ok((
            Target::Component {
                ty,
                function: function.to_owned(),
            },
            desc,
        ))
    }

    /// Calls a module's own function for a rule: `entity` is the one the rule is for, if any, and
    /// `events` what `system_event` gives it.
    fn call_module_function(
        &mut self,
        world: &mut World,
        label: &str,
        name: &str,
        entity: Option<Entity>,
        args: &[PropertyValue],
        events: &[Fired],
    ) -> Result<(), String> {
        let Some(function) = self.module_functions.get(name).cloned() else {
            return Err(format!("no loaded module has `{name}`"));
        };
        let args: Vec<AckeeValue> = args
            .iter()
            .filter_map(crate::values::to_abi_value)
            .collect();
        let entity = entity.unwrap_or_else(|| crate::from_abi_entity(AckeeEntity::default()));
        let delta = world.resource::<RuleDelta>().map_or(0.0, |d| d.0);
        let mut state = HostState::new(self);
        state.system_label = Some(label.to_owned());
        let mut run = SystemRun::for_rule(world, delta, events);
        state.system = (&raw mut run).cast();
        let mut out = AckeeValue {
            type_: 0,
            _reserved: 0,
            data: AckeeValueData { u64_: 0 },
        };
        let status = state.call_object_for(
            world,
            entity,
            std::ptr::null_mut(),
            function.abi_minor,
            // SAFETY: the function of a loaded module (`end_functions` forgets them before the
            // code goes), with a context valid for the call and arguments checked against its
            // parameters when the rule was.
            |context| unsafe {
                (function.invoke)(
                    std::ptr::null_mut(),
                    context,
                    args.as_ptr(),
                    args.len() as u32,
                    &mut out,
                )
            },
        );
        state.system = std::ptr::null_mut();
        self.finish(world, state);
        match status {
            ACKEE_OK => Ok(()),
            _ => Err(format!("`{name}` failed")),
        }
    }
}

/// The arguments in the function's order, each fitting its parameter.
fn rule_args(
    function: &FunctionDesc,
    call: &str,
    params: &BTreeMap<String, ackee_scene::format::PropertyLiteral>,
) -> Result<Vec<PropertyValue>, String> {
    if let Some(unknown) = params
        .keys()
        .find(|name| !function.params.iter().any(|p| p.name == **name))
    {
        let known: Vec<&str> = function.params.iter().map(|p| p.name.as_str()).collect();
        return Err(format!(
            "`{call}` has no parameter `{unknown}` (it takes {})",
            match known.is_empty() {
                true => "none".to_owned(),
                false => known.join(", "),
            }
        ));
    }
    function
        .params
        .iter()
        .map(|param| {
            if param.ty == TypeDesc::Entity {
                return Err(format!(
                    "`{call}` takes an entity as `{}`, which a rule cannot name; the entity a \
                     rule is for is the function's own",
                    param.name
                ));
            }
            let literal = params
                .get(&param.name)
                .ok_or_else(|| format!("`{call}` needs the parameter `{}`", param.name))?;
            literal.to_value(&param.ty).ok_or_else(|| {
                format!("the parameter `{}` of `{call}` is {}", param.name, param.ty)
            })
        })
        .collect()
}

fn rule_system(desc: &RuleDesc, ready: ReadyRule) -> ExternalSystem {
    let stage = desc.stage.index();
    let label = ready.label.clone();
    let names = vec![format!("calls {}", desc.call)];
    ExternalSystem {
        label,
        stage,
        before: desc.before.clone(),
        after: desc.after.clone(),
        default_after: crate::host_data::default_after(stage as u32),
        replaces: None,
        access: Access::exclusive(),
        names,
        body: ExternalBody::Exclusive(Arc::new(move |world: &mut World| {
            if world.resource::<ScriptHost>().is_some() {
                world.resource_scope::<ScriptHost, _>(|world, host| ready.run(host, world));
            }
        })),
    }
}
