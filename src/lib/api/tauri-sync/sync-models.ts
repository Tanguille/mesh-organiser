import { currentUser } from "#lib/configuration.svelte";
import {
  beginSyncStep,
  globalSyncState,
  resetSyncState,
  SyncStage,
  SyncStep,
} from "#lib/sync.svelte";
import { invoke } from "@tauri-apps/api/core";
import { getContainer } from "../dependency_injection";
import { IModelApi, type Model } from "../shared/model_api";
import {
  uploadModels,
  type DirectoryScanModel,
} from "../tauri-online/tauri_import";
import { importState } from "#lib/import.svelte";
import { ImportStatus, ITauriImportApi } from "../shared/tauri_import_api";
import { IGroupApi } from "../shared/group_api";
import {
  fileTypeToPlainFileExtension,
  type IBlobApi,
} from "../shared/blob_api";
import { downloadFile } from "../tauri/tauri_import";
import {
  computeDifferences,
  resolveDirection,
  type ResourceSet,
} from "./algorithm";
import {
  defaultModelFilter,
  getAllModels,
  MAX_PAGE_SIZE,
} from "../shared/model_api";
import { runWithLimit } from "#lib/utils";

interface BlobPath {
  blob_id: number;
  blob_path: string;
}

async function finalizeSingleModelUpload(
  paths: BlobPath[],
  upload: DirectoryScanModel,
  serverModelApi: IModelApi,
  serverGroupApi: IGroupApi,
  toUpload: Model[],
  serverGroups: Map<number, string | undefined>,
): Promise<void> {
  const blobId = paths.find((x) => x.blob_path === upload.path)!.blob_id;
  const model = toUpload.find((x) => x.blob.id === blobId)!;

  model.id = upload.model_ids![0];
  // The upload's own import may have put the model in a new group, which group sync replaces.
  // A model the server still had in its trash comes back as that same row with its real group,
  // though; detaching it would stamp that group newer than the local one and group sync would
  // then drop the model from it on both sides.
  const serverGroupId = serverGroups.get(model.id);
  if (
    serverGroupId !== undefined &&
    serverGroupId !== model.group?.uniqueGlobalId
  ) {
    await serverGroupApi.removeModelsFromGroup([model]);
  }
  await serverModelApi.editModel(model, true, true);
  globalSyncState.processedItems += 1;
}

async function stepUpload(
  toUpload: Model[],
  serverModelApi: IModelApi,
  serverGroupApi: IGroupApi,
): Promise<void> {
  beginSyncStep(SyncStep.Upload, toUpload.length);

  const paths = await invoke<BlobPath[]>("blobs_to_path", {
    blobIds: toUpload.map((x) => x.blob.id),
  });
  // Arguments: paths, recursive, sourceUrl, openInSlicer.
  const uploads = await uploadModels(
    paths.map((x) => x.blob_path),
    false,
    null,
    false,
  );
  importState.status = ImportStatus.Idle;

  const uploadedIds = uploads.uploaded_models.map(
    (upload) => upload.model_ids![0],
  );
  const serverGroups = new Map<number, string | undefined>();
  for (let start = 0; start < uploadedIds.length; start += MAX_PAGE_SIZE) {
    // At most one model can match each id, so the complete batch fits in one page.
    const models = await serverModelApi.getModels(
      defaultModelFilter({
        modelIds: uploadedIds.slice(start, start + MAX_PAGE_SIZE),
      }),
      1,
      MAX_PAGE_SIZE,
    );
    for (const model of models) {
      serverGroups.set(model.id, model.group?.uniqueGlobalId);
    }
  }

  await runWithLimit(uploads.uploaded_models, (upload) =>
    finalizeSingleModelUpload(
      paths,
      upload,
      serverModelApi,
      serverGroupApi,
      toUpload,
      serverGroups,
    ),
  );
}

async function downloadSingleModel(
  serverModel: Model,
  serverBlobApi: IBlobApi,
  localModelApi: IModelApi,
  localImportApi: ITauriImportApi,
): Promise<void> {
  const downloadUrl = await serverBlobApi.getBlobDownloadUrl(serverModel.blob);
  // The server download returns unpacked bytes for zipped blob types.
  const extension = fileTypeToPlainFileExtension(serverModel.blob.filetype);
  const download = await downloadFile(downloadUrl, `model${extension}`);

  // TODO: This isn't great
  const localImportState = await localImportApi.startImportProcess(
    [download.path],
    {
      delete_after_import: true,
      recursive: false,
      direct_open_in_slicer: false,
      import_as_path: false,
    },
  );

  const id = localImportState.imported_models.at(0)?.model_ids.at(0);
  if (localImportState.status === ImportStatus.Failure || id === undefined) {
    throw new Error(
      `Failed to import synced model "${serverModel.name}": ${localImportState.failure_reason ?? "No model was imported"}`,
    );
  }
  serverModel.id = id;
  await localModelApi.editModel(serverModel, true, true);
  globalSyncState.processedItems += 1;
  importState.status = ImportStatus.Idle;
}

async function stepDownload(
  toDownload: Model[],
  serverBlobApi: IBlobApi,
  localModelApi: IModelApi,
  localImportApi: ITauriImportApi,
): Promise<void> {
  beginSyncStep(SyncStep.Download, toDownload.length);

  await runWithLimit(toDownload, (serverModel) =>
    downloadSingleModel(
      serverModel,
      serverBlobApi,
      localModelApi,
      localImportApi,
    ),
  );
}

async function syncSingleModelToServer(
  syncToServer: ResourceSet<Model>,
  serverModelApi: IModelApi,
  isServerToLocal: boolean,
): Promise<void> {
  const { remote: serverModel, local: localModel } = resolveDirection(
    syncToServer,
    isServerToLocal,
  );

  localModel.id = serverModel.id;
  await serverModelApi.editModel(
    localModel,
    true,
    serverModel.uniqueGlobalId !== localModel.uniqueGlobalId,
  );
  globalSyncState.processedItems += 1;
}

async function stepSyncToRemote(
  syncToServer: ResourceSet<Model>[],
  serverModelApi: IModelApi,
  isServerToLocal: boolean,
): Promise<void> {
  beginSyncStep(SyncStep.UpdateMetadata, syncToServer.length);

  await runWithLimit(syncToServer, (modelSet) =>
    syncSingleModelToServer(modelSet, serverModelApi, isServerToLocal),
  );
}

async function stepDeleteFromRemote(
  toDelete: Model[],
  remoteApi: IModelApi,
): Promise<void> {
  beginSyncStep(SyncStep.Delete, toDelete.length);

  await remoteApi.deleteModels(toDelete);
  globalSyncState.processedItems = toDelete.length;
}

export async function syncModels(
  serverModelApi: IModelApi,
  serverGroupApi: IGroupApi,
  serverBlobApi: IBlobApi,
): Promise<void> {
  const lastSynced = currentUser.lastSync ?? new Date("2000");
  resetSyncState(SyncStage.Models);
  const localModelApi = getContainer().require<IModelApi>(IModelApi);
  const localGroupApi = getContainer().require<IGroupApi>(IGroupApi);
  const localImportApi =
    getContainer().require<ITauriImportApi>(ITauriImportApi);

  const [serverModels, localModels] = await Promise.all([
    getAllModels(serverModelApi),
    getAllModels(localModelApi),
  ]);

  const syncState = computeDifferences(localModels, serverModels, lastSynced);
  const removeGroupFromModelsLocal = [];
  const removeGroupFromModelsServer = [];

  for (const upload of Array.from(syncState.toUpload)) {
    const relatedDownload = syncState.toDownload.find(
      (serverModel) => serverModel.blob.sha256 === upload.blob.sha256,
    );

    if (!relatedDownload) {
      continue;
    }

    // If we get here, we're in some kind of in progress sync state. Now to figure out which!
    syncState.toDownload.splice(
      syncState.toDownload.indexOf(relatedDownload),
      1,
    );
    syncState.toUpload.splice(syncState.toUpload.indexOf(upload), 1);

    if (
      upload.lastModified.getTime() > relatedDownload.lastModified.getTime()
    ) {
      // If the local model is newer, it's likely that the server download got cancelled mid-way through
      syncState.syncToLocal.push({
        local: upload,
        server: relatedDownload,
      });
      removeGroupFromModelsLocal.push(upload);
    } else {
      // If the server model is newer, it's likely that the local upload got cancelled mid-way through
      syncState.syncToServer.push({
        local: upload,
        server: relatedDownload,
      });
      removeGroupFromModelsServer.push(relatedDownload);
    }
  }

  if (syncState.toUpload.length > 0) {
    await stepUpload(syncState.toUpload, serverModelApi, serverGroupApi);
  }

  if (syncState.toDownload.length > 0) {
    await stepDownload(
      syncState.toDownload,
      serverBlobApi,
      localModelApi,
      localImportApi,
    );
  }

  if (removeGroupFromModelsLocal.length > 0) {
    await localGroupApi.removeModelsFromGroup(removeGroupFromModelsLocal);
  }

  if (removeGroupFromModelsServer.length > 0) {
    await serverGroupApi.removeModelsFromGroup(removeGroupFromModelsServer);
  }

  if (syncState.syncToServer.length > 0) {
    await stepSyncToRemote(syncState.syncToServer, serverModelApi, false);
  }

  if (syncState.syncToLocal.length > 0) {
    await stepSyncToRemote(syncState.syncToLocal, localModelApi, true);
  }

  if (syncState.toDeleteServer.length > 0) {
    await stepDeleteFromRemote(syncState.toDeleteServer, serverModelApi);
  }

  if (syncState.toDeleteLocal.length > 0) {
    await stepDeleteFromRemote(syncState.toDeleteLocal, localModelApi);
  }
}
