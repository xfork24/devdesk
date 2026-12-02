export const name = 'devdesk-model-catalog';
export const inject = ['llm', 'loader'];

export function apply(ctx) {
  setImmediate(async () => {
    try {
      await ctx.get('loader')?.await();
      const provider = process.env.DEVDESK_CATALOG_ROUTE;
      const llm = ctx.get('llm');
      const directory = await llm.listModels(provider);
      if (directory.length > 256) throw new Error('Model catalog exceeds size limit');
      const resolve = llm.resolveModelInfo ?? llm.resolveModel;
      const models = await Promise.all(directory.map(async ({ id, name }) => {
        const details = await resolve?.call(llm, provider, id).catch(() => null);
        return {
          id,
          displayName: name,
          context_window: details?.context?.contextWindow,
          max_output_tokens: details?.defaultMaxTokens,
        };
      }));
      process.stdout.write(`DEVDESK_DSH_MODELS=${JSON.stringify(models)}\n`, () => process.exit(0));
    } catch {
      // The service exception can contain configuration or credentials.
      process.exit(1);
    }
  });
}
