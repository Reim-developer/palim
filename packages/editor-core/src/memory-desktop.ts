/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Desktop-only facets of the preview backend. Git,
 * databases, review sessions, and plugins run in the
 * desktop core; the preview reports that honestly instead
 * of faking them. The few read-only listings that have an
 * honest empty answer (git status, review list, plugin
 * list) live in memory-unavailable. */

import type {
  DatabaseBackend,
  GitBackend,
  PluginBackend,
  ReviewBackend,
} from "./types";

/** One desktop-only method: refuses with the feature named. */
function unavailable<T>(feature: string): () => Promise<T> {
  return async () => {
    throw new Error(`${feature} is available in the desktop app`);
  };
}

type DesktopOnlyFacets = Omit<
  GitBackend,
  "gitStatus"
> &
  DatabaseBackend &
  Omit<ReviewBackend, "reviewList"> &
  Omit<PluginBackend, "pluginList">;

export function createDesktopOnlyFacets(): DesktopOnlyFacets {
  const git = unavailable<never>("Git");
  const database = unavailable<never>("Database browsing");
  const merge = unavailable<never>("Merge review");
  const agent = unavailable<never>("Agent review");
  const plugins = unavailable<never>("Plugins");
  return {
    gitDiff: git,
    gitStage: git,
    gitUnstage: git,
    gitCommit: git,
    gitBranches: git,
    gitCreateBranch: git,
    gitSwitchBranch: git,
    gitDeleteBranch: git,
    gitStashList: git,
    gitStashPush: git,
    gitStashPop: git,
    gitStashDrop: git,
    gitRemotes: git,
    gitFetch: git,
    gitPush: git,
    dbPickOpen: database,
    dbOpen: database,
    dbOpenWritable: database,
    dbConnectPostgres: database,
    dbExecute: database,
    dbBegin: database,
    dbCommit: database,
    dbRollback: database,
    dbClose: database,
    dbSchema: database,
    dbTablePage: database,
    dbQuery: database,
    mergeStart: merge,
    mergeApply: merge,
    mergeDiscard: merge,
    agentPropose: agent,
    agentApply: agent,
    agentDiscard: agent,
    agentRollback: agent,
    agentDiscardApplied: agent,
    pluginInspect: plugins,
    pluginInstall: plugins,
    pluginEnable: plugins,
    pluginDisable: plugins,
    pluginUninstall: plugins,
    pluginCall: plugins,
    pluginCallText: plugins,
    imageApplyPlugin: plugins,
    imageSaveEdit: plugins,
    imageDiscardEdit: plugins,
  };
}
