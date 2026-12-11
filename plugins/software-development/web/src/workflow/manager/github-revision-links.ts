type MarkdownNode = {
  type: string;
  value?: string;
  url?: string;
  children?: MarkdownNode[];
  position?: { start: { offset?: number }; end: { offset?: number } };
};

const commit = /(?<![\da-f])([\da-f]{40})(?![\da-f])/giu;

export function githubRevisionLinks() {
  return (tree: MarkdownNode) => {
    const repositories = new Map<string, string>();
    const collect = (node: MarkdownNode) => {
      if (node.type === "link" && node.url) {
        const repository = node.url.match(
          /^https?:\/\/github\.com\/([\w.-]+\/[\w.-]+)(?=\/|[?#]|$)/i,
        )?.[1];
        if (repository)
          repositories.set(
            repository.toLowerCase(),
            `https://github.com/${repository}`,
          );
      }
      node.children?.forEach(collect);
    };
    collect(tree);
    // A SHA alone cannot identify its repository. Never guess between repos.
    if (repositories.size !== 1) return;
    const repository = repositories.values().next().value;
    if (!repository) return;
    const revisions = (parent: MarkdownNode) => {
      parent.children = parent.children?.flatMap((node) => {
        if (node.type === "link" || node.type === "linkReference")
          return [node];
        if (
          node.type === "inlineCode" &&
          /^[\da-f]{40}$/i.test(node.value || "")
        )
          return [
            {
              type: "link",
              url: `${repository}/commit/${node.value}`,
              children: [node],
            },
          ];
        if (node.type === "text" && node.value) {
          const nodes: MarkdownNode[] = [];
          let offset = 0;
          for (const match of node.value.matchAll(commit)) {
            if (match.index > offset)
              nodes.push({
                type: "text",
                value: node.value.slice(offset, match.index),
              });
            nodes.push({
              type: "link",
              url: `${repository}/commit/${match[1]}`,
              children: [{ type: "text", value: match[1] }],
            });
            offset = match.index + match[1].length;
          }
          if (offset < node.value.length)
            nodes.push({ type: "text", value: node.value.slice(offset) });
          return nodes.length ? nodes : [node];
        }
        if (node.children) revisions(node);
        return [node];
      });
    };
    revisions(tree);
  };
}
