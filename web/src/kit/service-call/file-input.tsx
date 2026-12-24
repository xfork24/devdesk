import { useState } from "react";
import { accepted, type ChosenFile } from "./files";

const states = { uploading: "上传中", uploaded: "已上传", failed: "上传失败" };

const sizeText = (bytes: number) =>
  bytes < 1024 * 1024
    ? `${Math.max(1, Math.round(bytes / 1024))} KB`
    : `${(bytes / 1024 / 1024).toFixed(1)} MB`;

/** The files of one submission, in the order the service receives them. */
export function FileInput({
  label,
  accept,
  min,
  max,
  files,
  disabled,
  onChange,
}: {
  label: string;
  accept?: string[];
  min: number;
  max: number;
  files: ChosenFile[];
  disabled: boolean;
  onChange: (files: ChosenFile[]) => void;
}) {
  const [refused, setRefused] = useState<string[]>([]);
  const move = (from: number, to: number) => {
    const next = files.filter((_, index) => index !== from);
    next.splice(to, 0, files[from]);
    onChange(next);
  };
  return (
    <div className="service-field">
      <label data-required={min > 0 || undefined}>
        {label}（{min}..{max} 个）
        <input
          type="file"
          name="files"
          multiple={max > 1}
          accept={accept?.join(",")}
          disabled={disabled}
          onChange={(event) => {
            const picked = [...(event.target.files ?? [])];
            // Choosing the same file again must be noticed.
            event.target.value = "";
            const fits = picked.filter((file) => accepted(file, accept));
            setRefused(
              picked
                .filter((file) => !fits.includes(file))
                .map((file) => file.name),
            );
            const added = fits.map((file) => ({
              id: crypto.randomUUID(),
              file,
            }));
            onChange(max > 1 ? [...files, ...added] : added.slice(0, 1));
          }}
        />
      </label>
      {refused.length > 0 && (
        <small className="error">
          不接受的文件类型：{refused.join("、")}。可用类型 {accept?.join("、")}
        </small>
      )}
      {files.length > 0 && (
        <ol className="service-files" aria-label="已选文件">
          {files.map((entry, index) => (
            <li key={entry.id}>
              <span>
                {entry.file.name} · {sizeText(entry.file.size)}
                {entry.state && ` · ${states[entry.state]}`}
              </span>
              {files.length > 1 && (
                <>
                  <button
                    type="button"
                    disabled={disabled || index === 0}
                    aria-label={`上移 ${entry.file.name}`}
                    onClick={() => move(index, index - 1)}
                  >
                    上移
                  </button>
                  <button
                    type="button"
                    disabled={disabled || index === files.length - 1}
                    aria-label={`下移 ${entry.file.name}`}
                    onClick={() => move(index, index + 1)}
                  >
                    下移
                  </button>
                </>
              )}
              <button
                type="button"
                disabled={disabled}
                aria-label={`移除 ${entry.file.name}`}
                onClick={() => onChange(files.filter((old) => old !== entry))}
              >
                移除
              </button>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
