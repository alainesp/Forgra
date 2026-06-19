use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::Value;

use crate::id_validation::validate_workflow_id;
use crate::workflows::types::Workflow;

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowSummary {
    pub id: String,
    pub description: String,
    pub input_schema: Value,
}

pub struct WorkflowRegistry {
    workflows: BTreeMap<String, Box<dyn Workflow>>,
}

impl WorkflowRegistry {
    pub fn new(workflows: impl IntoIterator<Item = Box<dyn Workflow>>) -> Result<Self> {
        let mut map = BTreeMap::new();
        for workflow in workflows {
            let id = workflow.id();
            validate_workflow_id(id)?;
            let id = id.to_owned();
            if map.insert(id.clone(), workflow).is_some() {
                bail!("duplicate workflow id '{id}'");
            }
        }

        Ok(Self { workflows: map })
    }

    pub fn require(&self, id: &str) -> Result<&dyn Workflow> {
        validate_workflow_id(id)?;
        self.workflows
            .get(id)
            .map(Box::as_ref)
            .ok_or_else(|| anyhow::anyhow!("unknown workflow '{id}'"))
    }

    pub fn list(&self) -> Vec<WorkflowSummary> {
        self.workflows
            .values()
            .filter(|workflow| !workflow.hidden_from_lists())
            .map(|workflow| WorkflowSummary {
                id: workflow.id().to_owned(),
                description: workflow.description().to_owned(),
                input_schema: workflow.input_schema(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use crate::workflows::types::{WorkflowGraph, WorkflowInput};

    use super::*;

    struct TestWorkflow(&'static str);

    fn workflow(id: &'static str) -> Box<dyn Workflow> {
        Box::new(TestWorkflow(id))
    }

    impl Workflow for TestWorkflow {
        fn id(&self) -> &'static str {
            self.0
        }

        fn description(&self) -> &'static str {
            "test"
        }

        fn graph(&self, _input: &WorkflowInput) -> Result<WorkflowGraph> {
            unreachable!("registry tests do not build workflow graphs")
        }
    }

    #[test]
    fn rejects_duplicate_ids() {
        let registry = WorkflowRegistry::new([workflow("same"), workflow("same")]);
        assert!(registry.is_err());
    }

    #[test]
    fn registers_lists_and_requires_workflows() {
        let registry = WorkflowRegistry::new([workflow("beta"), workflow("alpha")]).unwrap();

        let workflow = registry.require("alpha").unwrap();
        assert_eq!(workflow.description(), "test");
        assert!(
            registry
                .require("missing")
                .err()
                .unwrap()
                .to_string()
                .contains("unknown workflow")
        );
        assert_eq!(
            registry
                .list()
                .into_iter()
                .map(|summary| (summary.id, summary.description))
                .collect::<Vec<_>>(),
            [
                ("alpha".to_owned(), "test".to_owned()),
                ("beta".to_owned(), "test".to_owned())
            ]
        );
    }

    #[test]
    fn rejects_invalid_workflow_ids_for_registration_and_lookup() {
        let registry = WorkflowRegistry::new(Vec::new()).unwrap();
        for id in [
            " ",
            "bad/id",
            r"bad\id",
            ".",
            "..",
            "C:",
            r"C:\repo",
            r"\\?\C:\repo",
            r"\\server\share",
            "bad id",
            "bad\nid",
            "Plan",
        ] {
            let registration = WorkflowRegistry::new([workflow(id)]);
            assert!(
                registration
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("workflow id"),
                "{id:?}"
            );

            let lookup_error = registry.require(id).err().unwrap().to_string();
            assert!(
                lookup_error.contains("workflow id") && !lookup_error.contains("unknown workflow"),
                "{id:?}: {lookup_error}"
            );
        }
    }
}
