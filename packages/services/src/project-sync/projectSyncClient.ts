// Pure browser contract types for project sync (Node runtime removed in Route B).
import { ServiceChannels } from "@nibi/shared";
import { createServiceDescriptor } from "../descriptors.js";

export interface ProjectManifest {
  projectId: string;
  serverUrl: string;
  baseVersion: number;
  baseFiles: Record<string, string>;
  updatedAt?: string;
}

export interface MergeConflictDetail {
  path: string;
  reason: string;
  baseSha: string | null;
  headSha: string | null;
  localSha: string | null;
}

export interface ProjectSummary {
  id: string;
  name: string;
  role: "owner" | "editor" | "viewer";
  headVersion: number;
  members?: number;
  headKind?: string | null;
  headConflicts?: MergeConflictDetail[];
}

export interface VersionFileSet {
  revision: number;
  files: Record<string, string>;
  deleted: string[];
  message?: string;
  parents?: number[];
  kind?: string;
  conflicts?: MergeConflictDetail[];
}

export type UploadResult =
  | { kind: "committed"; revision: number; uploadedObjects: number; reusedObjects: number }
  | {
      kind: "merged";
      revision: number;
      baseVersion: number;
      parents: number[];
      mergedPaths: string[];
      takenRemotePaths: string[];
      takenLocalPaths: string[];
      pulled: boolean;
      pullError?: string;
    }
  | { kind: "up_to_date"; headVersion: number; pulled: boolean; pullError?: string }
  | {
      kind: "conflict";
      headVersion: number;
      draftRevision?: number | null;
      conflictingPaths: string[];
      conflicts?: MergeConflictDetail[];
      message: string;
    };

export type ConflictChoice = "ours" | "theirs";

export interface ResolveConflictResult {
  kind: "merge" | "draft";
  revision: number;
  resolved: number;
  conflictsRemaining: MergeConflictDetail[];
  pulled: boolean;
  pullError?: string;
}

export type PullResult = {
  revision: number;
  written: number;
  removed: number;
  backupDir: string | null;
};

export interface IProjectSyncService {
  createProject(name: string): Promise<{ project: ProjectSummary; inviteCode: string }>;
  joinProject(inviteCode: string): Promise<ProjectSummary>;
  listProjects(): Promise<ProjectSummary[]>;
  projectStatus(
    projectId: string,
  ): Promise<{ project: ProjectSummary; headVersion: number; members: unknown[] }>;
  getVersion(projectId: string, revision: number): Promise<VersionFileSet>;
  upload(workspacePath: string, projectId: string, message?: string): Promise<UploadResult>;
  pull(workspacePath: string, projectId: string): Promise<PullResult>;
  resolveConflicts(
    workspacePath: string,
    projectId: string,
    revision: number,
    choices: Record<string, ConflictChoice>,
  ): Promise<ResolveConflictResult>;
}

export const IProjectSyncService = createServiceDescriptor<IProjectSyncService>(
  ServiceChannels.ProjectSync,
);
