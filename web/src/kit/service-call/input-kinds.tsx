import { useState, type ReactNode } from "react";
import type { Row } from "../../sdk/rpc-types";
import { initial, Unparsed } from "./draft";
import {
  labelOf,
  useForm,
  type FieldHint,
  type FieldProps,
} from "./form-context";
import { RequestReference, ServiceTarget } from "./reference-inputs";
import {
  alternatives,
  constraintsOf,
  effective,
  requiredFirst,
  resolve,
  typeOf,
} from "./schema-shape";

/** One shape of input the page can edit. Kinds nest: a list holds any kind, an
 * object holds fields of any kind. A new shape is one more entry here, and
 * every service whose contract uses it gets it without a page of its own. */
type Kind = {
  id: string;
  match: (schema: Row, hint: FieldHint, root: Row) => boolean;
  /** Edited in place under one label; other kinds bring their own frame. */
  inline: boolean;
  render: (props: FieldProps) => ReactNode;
};

const nameOf = (path: string) => "input:" + path;
const text = (value: unknown) =>
  value == null ? "" : typeof value === "string" ? value : String(value);

function NumberInput({ path, schema, value, required, onChange }: FieldProps) {
  const { disabled } = useForm();
  // The text as typed: "1." is not a number yet and must not be wiped.
  const [typed, setTyped] = useState(text(value));
  return (
    <input
      type="number"
      name={nameOf(path)}
      value={typed}
      required={required}
      disabled={disabled}
      min={schema.minimum}
      max={schema.maximum}
      step={schema.multipleOf ?? (typeOf(schema) === "integer" ? 1 : "any")}
      placeholder={placeholder(schema)}
      onChange={(event) => {
        setTyped(event.target.value);
        const number = event.target.valueAsNumber;
        onChange(Number.isNaN(number) ? undefined : number);
      }}
    />
  );
}

const placeholder = (schema: Row) =>
  schema.default == null ? undefined : `默认 ${text(schema.default)}`;

function TextInput(props: FieldProps & { type?: string }) {
  const { disabled } = useForm();
  return (
    <input
      type={props.type ?? "text"}
      name={nameOf(props.path)}
      value={text(props.value)}
      required={props.required}
      disabled={disabled}
      placeholder={placeholder(props.schema)}
      spellCheck={props.type ? undefined : false}
      onChange={(event) => props.onChange(event.target.value)}
    />
  );
}

/** Local wall-clock time on the page, an instant with its zone in the input. */
function DateTimeInput({ path, value, required, onChange }: FieldProps) {
  const { disabled } = useForm();
  const date = value ? new Date(text(value)) : undefined;
  const local =
    date && !Number.isNaN(date.valueOf())
      ? new Date(date.valueOf() - date.getTimezoneOffset() * 60_000)
          .toISOString()
          .slice(0, 16)
      : "";
  return (
    <input
      type="datetime-local"
      name={nameOf(path)}
      value={local}
      required={required}
      disabled={disabled}
      onChange={(event) =>
        onChange(
          event.target.value
            ? new Date(event.target.value).toISOString()
            : undefined,
        )
      }
    />
  );
}

function Choice({ path, schema, value, required, onChange }: FieldProps) {
  const { disabled } = useForm();
  const values: unknown[] = schema.enum ?? [schema.const];
  return (
    <select
      name={nameOf(path)}
      value={value === undefined ? "" : text(value)}
      required={required}
      disabled={disabled}
      onChange={(event) =>
        onChange(values.find((item) => text(item) === event.target.value))
      }
    >
      {(!required || value === undefined) && (
        <option value="">
          {required
            ? "请选择"
            : schema.default == null
              ? "未指定"
              : `默认（${text(schema.default)}）`}
        </option>
      )}
      {values.map((item) => (
        <option key={text(item)} value={text(item)}>
          {text(item)}
        </option>
      ))}
    </select>
  );
}

/** An optional yes/no has a third state: the caller did not say. */
function Switch(props: FieldProps) {
  const { disabled, hints } = useForm();
  if (props.required || hints[props.hintPath]?.widget === "checkbox")
    return (
      <input
        type="checkbox"
        name={nameOf(props.path)}
        checked={props.value === true}
        disabled={disabled}
        onChange={(event) => props.onChange(event.target.checked)}
      />
    );
  return (
    <select
      name={nameOf(props.path)}
      value={text(props.value)}
      disabled={disabled}
      onChange={({ target }) =>
        props.onChange(
          target.value === "" ? undefined : target.value === "true",
        )
      }
    >
      <option value="">
        {props.schema.default == null
          ? "未指定"
          : `默认（${props.schema.default ? "是" : "否"}）`}
      </option>
      <option value="true">是</option>
      <option value="false">否</option>
    </select>
  );
}

function MultiChoice({ schema, value, onChange }: FieldProps) {
  const { disabled, root } = useForm();
  const values: unknown[] = resolve(schema.items, root).enum;
  const chosen = Array.isArray(value) ? value : [];
  return (
    <div className="service-choices">
      {values.map((item) => (
        <label key={text(item)}>
          <input
            type="checkbox"
            checked={chosen.includes(item)}
            disabled={disabled}
            onChange={(event) => {
              const next = values.filter((other) =>
                other === item ? event.target.checked : chosen.includes(other),
              );
              onChange(next.length ? next : undefined);
            }}
          />
          {text(item)}
        </label>
      ))}
    </div>
  );
}

/** Row identities that survive removing one from the middle. */
function useRows(count: number) {
  const [ids, setIds] = useState<string[]>([]);
  const missing = count - ids.length;
  const current =
    missing > 0
      ? [...ids, ...Array.from({ length: missing }, () => crypto.randomUUID())]
      : ids.slice(0, count);
  if (missing !== 0) setIds(current);
  return {
    ids: current,
    remove: (at: number) => setIds(current.filter((_, i) => i !== at)),
  };
}

function List({ path, hintPath, schema, value, label, onChange }: FieldProps) {
  const { disabled, root } = useForm();
  const items = Array.isArray(value) ? value : [];
  const rows = useRows(items.length);
  const item = resolve(schema.items, root);
  const full = schema.maxItems != null && items.length >= schema.maxItems;
  return (
    <div className="service-list">
      {items.map((entry, index) => (
        <div className="service-list-row" key={rows.ids[index]}>
          <SchemaField
            path={`${path}.${index}`}
            hintPath={hintPath}
            schema={item}
            value={entry}
            required
            label={`${label} ${index + 1}`}
            onChange={(next) =>
              onChange(items.map((old, i) => (i === index ? next : old)))
            }
          />
          <button
            type="button"
            disabled={disabled}
            aria-label={`删除${label} ${index + 1}`}
            onClick={() => {
              rows.remove(index);
              const next = items.filter((_, i) => i !== index);
              onChange(next.length ? next : undefined);
            }}
          >
            删除
          </button>
        </div>
      ))}
      <button
        type="button"
        disabled={disabled || full}
        onClick={() => onChange([...items, initial(item, root) ?? ""])}
      >
        添加{label}
      </button>
    </div>
  );
}

function KeyValues({ path, hintPath, schema, value, onChange }: FieldProps) {
  const { disabled } = useForm();
  const [pairs, setPairs] = useState(() =>
    Object.entries((value as Row) ?? {}).map(([key, item]) => ({
      id: crypto.randomUUID(),
      key,
      item: item as unknown,
    })),
  );
  const update = (next: typeof pairs) => {
    setPairs(next);
    const named = next.filter(({ key }) => key.trim());
    onChange(
      named.length
        ? Object.fromEntries(named.map(({ key, item }) => [key.trim(), item]))
        : undefined,
    );
  };
  return (
    <div className="service-list">
      {pairs.map((pair, index) => {
        const set = (change: Partial<typeof pair>) =>
          update(
            pairs.map((old) => (old === pair ? { ...old, ...change } : old)),
          );
        return (
          <div className="service-list-row" key={pair.id}>
            <label>
              键 {index + 1}
              <input
                value={pair.key}
                disabled={disabled}
                onChange={(event) => set({ key: event.target.value })}
              />
            </label>
            <SchemaField
              path={`${path}.${pair.key}`}
              hintPath={hintPath}
              schema={schema.additionalProperties}
              value={pair.item}
              required
              label={`值 ${index + 1}`}
              onChange={(item) => set({ item })}
            />
            <button
              type="button"
              disabled={disabled}
              aria-label={`删除键值 ${index + 1}`}
              onClick={() => update(pairs.filter((old) => old !== pair))}
            >
              删除
            </button>
          </div>
        );
      })}
      <button
        type="button"
        disabled={disabled}
        onClick={() =>
          setPairs([
            ...pairs,
            { id: crypto.randomUUID(), key: "", item: undefined },
          ])
        }
      >
        添加键值
      </button>
    </div>
  );
}

function Alternatives(props: FieldProps) {
  const { disabled, root } = useForm();
  const branches = alternatives(props.schema, root)!;
  const [index, setIndex] = useState(0);
  const branch = branches[index];
  return (
    <>
      <label>
        填写方式
        <select
          value={index}
          disabled={disabled}
          onChange={(event) => {
            const next = Number(event.target.value);
            setIndex(next);
            props.onChange(initial(branches[next], root));
          }}
        >
          {branches.map((item, i) => (
            <option key={i} value={i}>
              {item.title ?? item.description ?? `方式 ${i + 1}`}
            </option>
          ))}
        </select>
      </label>
      <SchemaField
        {...props}
        key={index}
        schema={branch}
        label={labelOf(props.label, branch)}
        required
      />
    </>
  );
}

function JsonInput({ path, value, label, onChange }: FieldProps) {
  const { disabled } = useForm();
  const [typed, setTyped] = useState(() =>
    value === undefined
      ? ""
      : value instanceof Unparsed
        ? value.text
        : JSON.stringify(value, null, 2),
  );
  return (
    <textarea
      name={nameOf(path)}
      aria-label={label}
      rows={4}
      value={typed}
      disabled={disabled}
      placeholder="JSON"
      spellCheck={false}
      onChange={(event) => {
        const next = event.target.value;
        setTyped(next);
        if (!next.trim()) onChange(undefined);
        else
          try {
            onChange(JSON.parse(next));
          } catch {
            onChange(new Unparsed(next));
          }
      }}
    />
  );
}

const isMap = (schema: Row) =>
  typeOf(schema) === "object" &&
  !Object.keys(schema.properties ?? {}).length &&
  !!schema.additionalProperties &&
  typeof schema.additionalProperties === "object";

/** In order: a hint decides first, then the most specific shape. */
const kinds: Kind[] = [
  {
    id: "json",
    match: (_, hint) => hint.widget === "json",
    inline: false,
    render: (props) => <JsonInput {...props} />,
  },
  {
    id: "service_target",
    match: (_, hint) => hint.widget === "service_target",
    inline: false,
    render: (props) => <ServiceTarget {...props} />,
  },
  {
    id: "request_ref",
    match: (_, hint) => hint.widget === "request_ref",
    inline: true,
    render: (props) => <RequestReference {...props} />,
  },
  {
    id: "choice",
    match: (schema) => !!schema.enum || "const" in schema,
    inline: true,
    render: (props) => <Choice {...props} />,
  },
  {
    id: "alternatives",
    match: (schema, _, root) => !!alternatives(schema, root),
    inline: false,
    render: (props) => <Alternatives {...props} />,
  },
  {
    id: "multi_choice",
    match: (schema, _, root) =>
      typeOf(schema) === "array" && !!resolve(schema.items, root).enum,
    inline: false,
    render: (props) => <MultiChoice {...props} />,
  },
  {
    id: "list",
    match: (schema) => typeOf(schema) === "array" && !!schema.items,
    inline: false,
    render: (props) => <List {...props} />,
  },
  {
    id: "map",
    match: isMap,
    inline: false,
    render: (props) => <KeyValues {...props} />,
  },
  {
    id: "object",
    match: (schema) => typeOf(schema) === "object" && !!schema.properties,
    inline: false,
    render: (props) => (
      <SchemaFields
        path={props.path}
        hintPath={props.hintPath}
        schema={props.schema}
        value={props.value}
        onChange={props.onChange}
      />
    ),
  },
  {
    id: "switch",
    match: (schema) => typeOf(schema) === "boolean",
    inline: true,
    render: (props) => <Switch {...props} />,
  },
  {
    id: "number",
    match: (schema) => ["integer", "number"].includes(typeOf(schema) ?? ""),
    inline: true,
    render: (props) => <NumberInput {...props} />,
  },
  {
    id: "date",
    match: (schema, hint) =>
      typeOf(schema) === "string" &&
      (hint.widget === "date" || schema.format === "date"),
    inline: true,
    render: (props) => <TextInput {...props} type="date" />,
  },
  {
    id: "datetime",
    match: (schema, hint) =>
      typeOf(schema) === "string" &&
      (hint.widget === "datetime" || schema.format === "date-time"),
    inline: true,
    render: (props) => <DateTimeInput {...props} />,
  },
  {
    id: "textarea",
    match: (schema, hint) =>
      typeOf(schema) === "string" && hint.widget === "textarea",
    inline: true,
    render: (props) => <LongText {...props} />,
  },
  {
    id: "text",
    match: (schema) => typeOf(schema) === "string",
    inline: true,
    render: (props) => <TextInput {...props} />,
  },
  // Anything else is still callable.
  {
    id: "any",
    match: () => true,
    inline: false,
    render: (props) => <JsonInput {...props} />,
  },
];

function LongText({ path, schema, value, required, onChange }: FieldProps) {
  const { disabled } = useForm();
  return (
    <textarea
      name={nameOf(path)}
      rows={4}
      value={text(value)}
      required={required}
      disabled={disabled}
      placeholder={placeholder(schema)}
      onChange={(event) => onChange(event.target.value)}
    />
  );
}

function Notes({
  path,
  schema,
  hint,
  label,
}: {
  path: string;
  schema: Row;
  hint: FieldHint;
  label: string;
}) {
  const { problems } = useForm();
  const limits = constraintsOf(schema).filter(
    (item) => !/^(可选|固定为|不能为空)/.test(item),
  );
  const about = [
    schema.description !== label && schema.description,
    hint.widget === "directory" && "填写服务所在机器上的路径",
    ...limits,
  ].filter(Boolean);
  const wrong = problems.filter((item) => item.path === path);
  return (
    <>
      {about.length > 0 && <small className="muted">{about.join("；")}</small>}
      {wrong.map((item) => (
        <small className="error" key={item.message}>
          {label}：{item.message}
        </small>
      ))}
    </>
  );
}

/** One field of any kind, with its label, its limits and what is wrong with it. */
export function SchemaField(props: FieldProps) {
  const { hints, root, disabled } = useForm();
  const [json, setJson] = useState(false);
  const schema = resolve(props.schema, root);
  const hint = hints[props.hintPath] ?? {};
  const kind = kinds.find((item) => item.match(schema, hint, root))!;
  const field = { ...props, schema };
  const notes = (
    <Notes path={props.path} schema={schema} hint={hint} label={props.label} />
  );
  if (kind.inline)
    return (
      <div className="service-field" data-kind={kind.id}>
        <label data-required={props.required || undefined}>
          {props.label}
          {kind.render(field)}
        </label>
        {notes}
      </div>
    );
  const optionalGroup = !props.required && kind.id === "object";
  const open = !optionalGroup || props.value !== undefined;
  const editsJson = kind.id === "json" || kind.id === "any";
  return (
    <fieldset className="service-field" data-kind={kind.id}>
      <legend data-required={props.required || undefined}>{props.label}</legend>
      {notes}
      <div className="service-field-options">
        {optionalGroup && (
          <label>
            <input
              type="checkbox"
              checked={open}
              disabled={disabled}
              onChange={(event) =>
                props.onChange(
                  event.target.checked ? initial(schema, root) : undefined,
                )
              }
            />
            填写{props.label}
          </label>
        )}
        {!editsJson && (
          <button
            type="button"
            className="text-button"
            data-json-toggle={nameOf(props.path)}
            aria-pressed={json}
            disabled={disabled}
            onClick={() => setJson(!json)}
          >
            {json ? "按字段填写" : "按 JSON 编辑"}
          </button>
        )}
      </div>
      {json ? <JsonInput {...field} /> : open && kind.render(field)}
    </fieldset>
  );
}

/** The fields of an object that apply to its present values, in hint order;
 * without hints the required ones come first. */
export function SchemaFields({
  path = "",
  hintPath = "",
  schema,
  value,
  onChange,
  skip = [],
}: {
  path?: string;
  hintPath?: string;
  schema: Row;
  value: unknown;
  onChange: (value: unknown) => void;
  /** Fields that are shown elsewhere. */
  skip?: string[];
}) {
  const { root, hints } = useForm();
  const current = (value ?? {}) as Row;
  const own = effective(schema, current, root);
  const under = (base: string, key: string) => (base ? `${base}.${key}` : key);
  const order = (key: string) =>
    hints[under(hintPath, key)]?.order ?? Number.MAX_SAFE_INTEGER;
  // What the values require now does not count: fields must not move under the hand.
  const first = requiredFirst(resolve(schema, root).required);
  return (
    <>
      {Object.entries((own.properties ?? {}) as Record<string, Row>)
        .filter(
          ([key]) =>
            !skip.includes(key) && !hints[under(hintPath, key)]?.hidden,
        )
        .sort(([a], [b]) => order(a) - order(b) || first(a, b))
        .map(([key, raw]) => {
          const field = resolve(raw, root);
          return (
            <SchemaField
              key={key}
              path={under(path, key)}
              hintPath={under(hintPath, key)}
              schema={field}
              value={current[key]}
              required={!!own.required?.includes(key)}
              label={labelOf(key, field, hints[under(hintPath, key)])}
              onChange={(next) => onChange({ ...current, [key]: next })}
            />
          );
        })}
    </>
  );
}
