type ConversationTime = { finished?: number | null; started?: number | null };

const formatter = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  fractionalSecondDigits: 3,
  hourCycle: "h23",
});

export function byConversationStart(a: ConversationTime, b: ConversationTime) {
  return (b.started ?? -1) - (a.started ?? -1);
}

export function byConversationFinish(a: ConversationTime, b: ConversationTime) {
  return (b.finished ?? -1) - (a.finished ?? -1) || byConversationStart(a, b);
}

export function conversationTime(row: ConversationTime) {
  if (row.started != null) return `开始 ${formatter.format(row.started)}`;
  return "时间未记录";
}
