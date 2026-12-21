// 拒绝：带 code 的 Error，Host 把 code 和消息回给调用方。
export const refuse = (code, message) => Object.assign(new Error(message), { code });

export const technicalFailure = (message) => {
  throw refuse("invalid_experiment", message);
};
