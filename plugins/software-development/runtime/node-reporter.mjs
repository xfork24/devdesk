// Trusted reporter: isolated test diagnostics are data, never classification records.
import { types } from 'node:util';

const { isDate } = types;
const { getTime, toISOString } = Date.prototype;
const functionToString = Function.prototype.toString;

// Error.message/stack/cause are non-enumerable; retain them without invoking getters.
function diagnostic(value, seen = new WeakSet()) {
  if (value === null || ['string', 'number', 'boolean'].includes(typeof value)) return value;
  if (typeof value === 'function') return Reflect.apply(functionToString, value, []);
  if (typeof value !== 'object') return String(value);
  if (isDate(value)) {
    const time = Reflect.apply(getTime, value, []);
    return Number.isNaN(time) ? 'Invalid Date' : Reflect.apply(toISOString, value, []);
  }
  if (seen.has(value)) return '[Circular]';
  seen.add(value);
  const result = Array.isArray(value) ? [] : Object.create(null);
  if (value instanceof Error) {
    const name = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(value), 'name');
    if (name && 'value' in name) result.name = diagnostic(name.value, seen);
  }
  for (const [key, descriptor] of Object.entries(Object.getOwnPropertyDescriptors(value))) {
    if (key === 'length' && Array.isArray(value)) continue;
    result[key] = 'value' in descriptor ? diagnostic(descriptor.value, seen) : '[Accessor]';
  }
  seen.delete(value);
  return result;
}
export default async function* reporter(source) {
  for await (const event of source) {
    if (event.type === 'test:pass' && event.data.line === 1 && event.data.column === 1
        && (event.data.file === event.data.name || event.data.file?.endsWith('/' + event.data.name))) {
      yield JSON.stringify({devdesk_test_report:1,event:'fail',classification:'environment',reason:'empty_test_file'})+'\n';
    }
    if (event.type === 'test:fail') {
      const codes = []; let error = event.data.details?.error;
      for (let depth = 0; error && depth < 8; depth++, error = error.cause) codes.push(error.code || error.name || 'unknown');
      const classification = codes.includes('ERR_ASSERTION') || codes.includes('AssertionError') ? 'assertion' : event.data.details?.error?.failureType === 'subtestsFailed' ? 'aggregate' : 'environment';
      yield JSON.stringify({devdesk_test_report:1,event:'fail',classification,codes,diagnostic:diagnostic(event.data)})+'\n';
    }
    if (['test:stdout', 'test:stderr', 'test:diagnostic'].includes(event.type)) yield JSON.stringify({devdesk_test_report:1,event:'diagnostic',source:event.type,diagnostic:diagnostic(event.data)})+'\n';
    if (event.type === 'test:summary' && !event.data.file) yield JSON.stringify({devdesk_test_report:1,event:'summary',counts:event.data.counts})+'\n';
  }
}
