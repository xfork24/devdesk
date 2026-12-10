use super::*;

impl EntityStore for SqliteStore {
    fn purge_domain_work(
        &self,
        request: &Value,
        repository_cleanup: &dyn Fn(&Value) -> Result<()>,
    ) -> Result<Value> {
        self.purge_work(request, repository_cleanup)
    }
    fn finish_domain_work_purges(
        &self,
        repository_cleanup: &dyn Fn(&Value) -> Result<()>,
    ) -> Result<()> {
        self.finish_work_purges(repository_cleanup)
    }
    fn operational_read(&self, method: &str, params: &Value) -> Result<Value> {
        workflow_details::with_catalog(self, |catalog| {
            operational_reads::read(
                &self.connection,
                catalog,
                self.project_id.as_deref(),
                method,
                params,
            )
        })
    }
    fn workspace_reading(&self, p: &Value) -> Result<Value> {
        workspace_read::read(self, p)
    }
    fn project_records(&self, method: &str, params: &Value) -> Result<Value> {
        workflow_details::with_catalog(self, |catalog| {
            project_records::read(&self.connection, catalog, method, params)
        })
    }
    fn project_metadata(&self) -> Result<Project> {
        execution_read::project(
            &*self.connection.read()?,
            self.project_id
                .as_deref()
                .ok_or_else(|| err("project_required", "项目元数据需要明确项目"))?,
        )
    }
    fn experience_headers(
        &self,
        after: Option<&str>,
    ) -> Result<devdesk_core::read_models::ExperienceHeaderPage> {
        experience_directory::headers(&self.connection, self.project_id.as_deref(), after)
    }
    fn experience_directory_source(
        &self,
        id: &str,
    ) -> Result<Option<devdesk_core::read_models::ExperienceDirectorySource>> {
        experience_directory::source(&self.connection, self.project_id.as_deref(), id)
    }
    fn domain_entity_page(
        &self,
        query: &devdesk_core::read_models::DomainEntityQuery,
    ) -> Result<devdesk_core::read_models::DomainEntityPage> {
        domain_entity_page::page(&self.connection, self.project_id.as_deref(), query)
    }
}
