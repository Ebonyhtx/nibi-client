/// <reference types="node" />

interface ImportMeta {
  env: { PROD: boolean; DEV: boolean; [key: string]: unknown };
}
