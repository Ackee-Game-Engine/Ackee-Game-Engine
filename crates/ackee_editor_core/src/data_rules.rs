//! The scene's rules declared in data (ADR 0159): listing them with what is wrong with each, and
//! changing them. A change writes the scene's rules file, as one undo step; the first rule of a
//! scene without one makes it, beside the scene.

use ackee_engine::scene::rules_file::{RuleDesc, RulesFile};
use ackee_engine::scripting_host::{RuleFunction, ScriptHost};

use crate::Editor;
use crate::editor::PlayState;
use crate::history::Edit;

/// One rule of the scene's rules file.
#[derive(Debug, Clone, PartialEq)]
pub struct DataRuleRow {
    pub desc: RuleDesc,
    /// Why it does not run with the modules loaded now, if it does not.
    pub problem: Option<String>,
    /// While playing, how many calls it has made.
    pub calls: Option<u64>,
}

impl Editor {
    /// The path of the scene's rules file, relative to the asset directory.
    pub fn rules_file(&self) -> Option<&str> {
        self.document().rules_file.as_deref()
    }

    /// The rules file as it is on disk; empty for a scene without one.
    pub fn read_data_rules(&self) -> Result<RulesFile, String> {
        let Some(path) = self.rules_file() else {
            return Ok(RulesFile::default());
        };
        std::fs::read_to_string(self.asset_root().join(path))
            .map_err(|e| e.to_string())
            .and_then(|text| RulesFile::parse(&text))
            .map_err(|e| format!("`{path}`: {e}"))
    }

    /// The scene's rules, each checked against the loaded modules.
    pub fn data_rules(&mut self) -> Result<Vec<DataRuleRow>, String> {
        if self.state() != PlayState::Editing {
            let host = self.world.resource::<ScriptHost>();
            return Ok(host
                .map(ScriptHost::data_rules)
                .unwrap_or_default()
                .into_iter()
                .map(|rule| DataRuleRow {
                    desc: rule.desc,
                    problem: rule.problem,
                    calls: Some(rule.calls),
                })
                .collect());
        }
        let file = self.read_data_rules()?;
        let problems = self.check_data_rules(&file);
        Ok(file
            .rules
            .into_iter()
            .zip(problems)
            .map(|(desc, problem)| DataRuleRow {
                desc,
                problem,
                calls: None,
            })
            .collect())
    }

    fn check_data_rules(&mut self, file: &RulesFile) -> Vec<Option<String>> {
        if self.world.resource::<ScriptHost>().is_none() {
            return vec![None; file.rules.len()];
        }
        self.world
            .resource_scope::<ScriptHost, _>(|world, host| host.check_data_rules(world, file))
    }

    /// The functions a rule can call.
    pub fn rule_functions(&self) -> Vec<RuleFunction> {
        self.world
            .resource::<ScriptHost>()
            .map(ScriptHost::rule_functions)
            .unwrap_or_default()
    }

    /// Adds a rule, or replaces the one called `replaces` (by default, the one of its own name).
    /// Returns why it would not run, if it would not: a rule may name a module not built yet.
    pub fn set_data_rule(
        &mut self,
        replaces: Option<&str>,
        rule: RuleDesc,
    ) -> Result<Option<String>, String> {
        let mut file = self.read_data_rules()?;
        let old = replaces.unwrap_or(&rule.name);
        let index = match file.rules.iter().position(|r| r.name == old) {
            Some(index) => {
                file.rules[index] = rule;
                index
            }
            None if replaces.is_some() => return Err(format!("no rule is called `{old}`")),
            None => {
                file.rules.push(rule);
                file.rules.len() - 1
            }
        };
        self.write_data_rules(&file, "Set Rule")?;
        Ok(self.check_data_rules(&file).swap_remove(index))
    }

    pub fn remove_data_rule(&mut self, name: &str) -> Result<(), String> {
        let mut file = self.read_data_rules()?;
        let count = file.rules.len();
        file.rules.retain(|r| r.name != name);
        if file.rules.len() == count {
            return Err(format!("no rule is called `{name}`"));
        }
        self.write_data_rules(&file, "Remove Rule")
    }

    /// Names the scene's rules file, or takes it off the scene with `None` (the file stays).
    pub fn set_rules_file(&mut self, path: Option<String>) -> Result<(), String> {
        self.editing_only()?;
        if let Some(path) = &path {
            let text = std::fs::read_to_string(self.asset_root().join(path))
                .map_err(|e| format!("`{path}`: {e}"))?;
            RulesFile::parse(&text).map_err(|e| format!("`{path}`: {e}"))?;
        }
        let before = self.document().rules_file.clone();
        self.perform(
            Edit::RulesFile {
                before,
                after: path,
            },
            "Rules File",
            None,
        )
    }

    fn editing_only(&self) -> Result<(), String> {
        match self.state() {
            PlayState::Editing => Ok(()),
            _ => Err("stop playing to change the scene's rules".into()),
        }
    }

    fn write_data_rules(&mut self, file: &RulesFile, label: &str) -> Result<(), String> {
        self.editing_only()?;
        file.check()?;
        let named = self.rules_file().map(str::to_owned);
        let path = match &named {
            Some(path) => path.clone(),
            None => self.new_rules_path()?,
        };
        let full = self.asset_root().join(&path);
        let write = Edit::File {
            path: path.clone().into(),
            before: std::fs::read_to_string(&full).ok(),
            after: Some(file.to_ron()),
        };
        let edit = match named {
            Some(_) => write,
            None => Edit::Batch(vec![
                write,
                Edit::RulesFile {
                    before: None,
                    after: Some(path),
                },
            ]),
        };
        self.perform(edit, label, None)?;
        self.history.seal();
        Ok(())
    }

    /// A free name beside the scene: `level.ron` gets `level.data_rules.ron`.
    fn new_rules_path(&self) -> Result<String, String> {
        let scene = self
            .scene_path()
            .ok_or("save the scene first; its rules file goes beside it")?;
        let relative = scene
            .strip_prefix(self.asset_root())
            .map_err(|_| "the scene is outside the asset directory")?;
        let stem = relative
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        (1..)
            .map(|n| match n {
                1 => relative.with_file_name(format!("{stem}.data_rules.ron")),
                n => relative.with_file_name(format!("{stem}_{n}.data_rules.ron")),
            })
            .find(|path| !self.asset_root().join(path).exists())
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .ok_or_else(|| "no free name for the rules file".into())
    }
}
