// 托管文件：包级测试入口，由 devdesk-domain template upgrade 整份覆盖，不要手改。
// 逐个服务按 Host 的 service_step 协议回放 services/<服务>/fixtures/*.json，源码和链接后的
// 单文件各跑一遍，并按 Host 的规则校验每一步的 effect。夹具实现在 SDK。
const { runPackageFixtures } = await import(process.env.DEVDESK_SDK_TESTING ?? "@devdesk/domain-sdk/testing");
await runPackageFixtures(new URL("..", import.meta.url));
