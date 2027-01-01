use super::*;

impl CatalogStore for SqliteStore {
    fn work_configuration_view(
        &self,
        owner: &str,
        project: Option<&str>,
        include_history: bool,
    ) -> Result<Value> {
        standard_reads::work_configuration(self, owner, project, include_history)
    }
    fn standard_work_snapshot(&self, usage_ref: Option<&str>) -> Result<ProjectState> {
        standard_reads::snapshot(self, usage_ref)
    }
    fn encode_runtime_record(&self, record: &ConfigurationRecord) -> Result<Value> {
        tool_calls::encode(self.configuration_snapshot()?.as_ref(), record)
    }
    fn encode_configuration_record(
        &self,
        catalog: &ConfigurationCatalogSnapshot,
        record: &ConfigurationRecord,
    ) -> Result<Value> {
        Ok(source_store::pack_record(&catalog.state, record)?.to_storage())
    }
    fn encode_configuration_value(
        &self,
        catalog: &ConfigurationCatalogSnapshot,
        value: &Value,
    ) -> Result<Value> {
        source_views::pack(&catalog.state, value)
    }
    fn restore_runtime_value(&self, value: &Value) -> Result<Value> {
        // Without a reference to a source there is nothing to look up in the catalog.
        if !source_views::uses_source_codec(value) {
            return source_views::restore(&Default::default(), value);
        }
        source_views::restore(&self.configuration_snapshot()?.state, value)
    }
    fn encode_runtime_value(&self, value: &Value) -> Result<Value> {
        source_views::pack(&self.configuration_snapshot()?.state, value)
    }
    fn encode_execution_task(&self, task: &ConfiguredAgentTask) -> Result<(Value, String)> {
        source_views::encode_task(self.configuration_snapshot()?.as_ref(), task)
    }
    fn encode_workflow_input_intent(&self, record: &ConfigurationRecord) -> Result<Value> {
        source_views::encode_workflow_input_intent(self.configuration_snapshot()?.as_ref(), record)
    }
    fn restore_runtime_record(&self, value: &Value) -> Result<Value> {
        tool_calls::restore(|| self.configuration_snapshot(), value)
    }
    // The isolated routes cannot mutate configuration, project metadata,
    // source definitions or the catalog clock. Do not drain runtime events
    // just to resolve a command's frozen configuration.
    fn catalog_generation(&self) -> Option<u64> {
        self.connection.catalog_generation()
    }
    fn catalog_revision(&self) -> Result<u64> {
        self.connection.clock_fact()
    }
    fn prepare_configuration_reset(
        &self,
        records: &[ConfigurationRecord],
        revision: u64,
    ) -> Result<ConfigurationPublication> {
        configuration_reset::prepare(&self.connection, true, records, revision)
    }
    fn configuration_snapshot(&self) -> Result<std::sync::Arc<ConfigurationCatalogSnapshot>> {
        self.catalog_cache.read(|| self.connection.raw_read(), true)
    }
}
