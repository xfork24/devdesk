import { createContext } from "react";
import type { Request } from "../sdk/rpc-types";
export const ConfigurationScope = createContext<
  | {
      request: Request;
      projectId?: string;
      storageNamespace?: string;
      navigateConfiguration?: (href: string) => void;
    }
  | undefined
>(undefined);

/** Whether a record is only looked at. Lists of choices then name what is chosen and no more. */
export const ConfigurationViewing = createContext(false);
