import type { Row } from "../sdk/rpc-types";
import { ManagerFiles } from "./ManagerPage";
import { serviceFileLabel } from "./service-view-data";

interface ServiceFilesProps {
  /** The request the files belong to, as `service.get` returns it. */
  item: Row;
  files: Row[];
  busy: boolean;
  act: (method: string, payload: Row) => Promise<unknown>;
  /** Offer to record that a returned file was received. */
  signable?: boolean;
}

/** Files of one service request, each with its download and, for returned ones, the receipt. */
export function ServiceFiles({
  item,
  files,
  busy,
  act,
  signable = false,
}: ServiceFilesProps) {
  return (
    <ManagerFiles
      files={files.map((file) => {
        const name = serviceFileLabel(item.files, file);
        return {
          id: file.file_id,
          name,
          actions: (
            <>
              <button
                type="button"
                disabled={busy}
                aria-label={`下载 ${name}`}
                onClick={() =>
                  void act("bridge.service.download", {
                    file_id: file.file_id,
                    revision: file.revision,
                  })
                }
              >
                下载
              </button>
              {signable &&
                (item.acknowledged?.[file.file_id] ? (
                  <span className="muted">已签收</span>
                ) : (
                  <button
                    type="button"
                    disabled={busy}
                    aria-label={`签收 ${name}`}
                    title="可选，仅记录已收到文件"
                    onClick={() =>
                      void act("service.acknowledge", {
                        command_id: "ack-" + file.file_id,
                        file_id: file.file_id,
                        revision: file.revision,
                        sha256: file.sha256,
                      })
                    }
                  >
                    签收
                  </button>
                ))}
            </>
          ),
        };
      })}
    />
  );
}
