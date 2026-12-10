type MarkdownNode = {
  type: string;
  value?: string;
  url?: string;
  children?: MarkdownNode[];
  position?: { start: { offset?: number }; end: { offset?: number } };
};

const chinesePunctuation = /[，。；：！？、（）【】《》“”‘’]/u;

// GFM treats Chinese punctuation following a bare URL as part of its address.
// Use the original source to distinguish those links from explicit Markdown,
// angle-bracket links and code, whose destinations must remain untouched.
export function markdownLinks() {
  return (tree: MarkdownNode, file: { value: unknown }) => {
    const source = String(file.value);
    const normalize = (parent: MarkdownNode) => {
      parent.children = parent.children?.flatMap((node) => {
        if (node.type === "link" && node.url) {
          const label = node.children?.[0];
          const start = node.position?.start.offset;
          const end = node.position?.end.offset;
          const literal =
            start === undefined || end === undefined
              ? undefined
              : source.slice(start, end);
          if (
            node.children?.length === 1 &&
            label?.type === "text" &&
            typeof literal === "string" &&
            label.value === literal &&
            /^(?:https?:\/\/|www\.)/i.test(literal)
          ) {
            const boundary = literal.search(chinesePunctuation);
            if (boundary > 0) {
              const address = literal.slice(0, boundary);
              return [
                {
                  ...node,
                  url: /^www\./i.test(address) ? `http://${address}` : address,
                  children: [{ type: "text", value: address }],
                },
                { type: "text", value: literal.slice(boundary) },
              ];
            }
          }
          return [node];
        }
        if (node.children) normalize(node);
        return [node];
      });
    };
    normalize(tree);
  };
}
