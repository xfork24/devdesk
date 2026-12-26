// The component kit entry: kernel-concept UI versioned with Web Core. A domain UI imports
// it as "@devdesk/web-kit", which the domain build redirects to /assets/devdesk-kit.mjs and
// keeps external, so the kit is not compiled into domain packages and its module state is
// the core's. Every module listed here is shared; a module only the software workbench
// uses does not belong here.
export * from "./AgentCatalog";
export * from "./DomainWorkspace";
export * from "./BusinessDirectory";
export * from "./ConfigurationLink";
export * from "./ConfigurationList";
export * from "./ConfigurationPages";
export * from "./ConfigurationUsage";
export * from "./DecisionOpinion";
export * from "./decision-author";
export * from "./DeliveryContent";
export * from "./DshProviderSettings";
export * from "./Integrations";
export * from "./InteractionQuestions";
export * from "./ManagerPage";
export * from "./ManagerResume";
export * from "./MarkdownPreview";
export * from "./PermissionProfileHistory";
export * from "./PermissionResources";
export * from "./PermissionTargetBinding";
export * from "./ProjectImprovement";
export * from "./ImprovementWorkspace";
export * from "./improvement-counts";
export * from "./ProjectOperations";
export * from "./OrchestrationDiscussion";
export * from "./PlanningProgress";
export * from "./RoleManager";
export * from "./ServiceRequests";
export * from "./ServiceWorkbench";
export * from "./ServiceViews";
export * from "./service-view-data";
export * from "./RoleConversation";
export * from "./RuntimePreparationStatus";
export * from "./RuntimeSettings";
export * from "./SpecLint";
export * from "./StandardDiff";
export * from "./StandardManager";
export * from "./TemplateSettings";
export * from "./WorkflowDeliveries";
export * from "./WorkflowInstanceView";
export * from "./WorkflowManager";
export * from "./WorkflowReasonText";
export * from "./WorkflowReferences";
export * from "./WorkflowSpecifications";
export * from "./WorkflowStageProgress";
export * from "./WorkflowStepInput";
export * from "./WorkflowTaskPreview";
export * from "./WorkbenchSettings";
export * from "./useRuntimeRefresh";
export * from "./configuration-links";
// The configuration editor's lazily loaded pages are its own; they share names with the
// components below, which are the ones a page imports.
export {
  preloadConfigurationTab,
  selectedConfigurationTab,
} from "./configuration-page-chunks";
export * from "./configuration-scope";
export * from "./configuration-state";
export * from "./configuration-ui";
export * from "./failure-labels";
export * from "./kernel-address";
export * from "./kernel-session";
export * from "./KernelConnection";
export * from "./markdown-links";
export * from "./ollama-endpoint";
export * from "./permission-resources-state";
export * from "./reading-state";
export * from "./reading";
export * from "./runtime-installations";
export * from "./workflow-material";
export { Integrations } from "./Integrations";
export { PermissionResources } from "./PermissionResources";
export { ResourceEditor } from "./AgentCatalog";
export { StandardManager } from "./StandardManager";
export { WorkflowManager } from "./WorkflowManager";
export * from "./MaterialPicker";
export * from "./WorkflowDelegations";
export * from "./MaterialReview";
export * from "./material-batch";
export * from "./WorkflowNavigation";
export * from "./WorkflowReadingPane";
export * from "./WorkflowExecutionDirectory";
export * from "./useRetainedReading";
export * from "./workflow-record-data";
export * from "./WorkflowMaterials";
export * from "./WorkflowControllerRecords";
