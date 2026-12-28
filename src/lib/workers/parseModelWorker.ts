import { BufferGeometry, Mesh, Group, type Object3D } from "three";
import {
  mergeGeometries,
  toCreasedNormals,
} from "three/examples/jsm/utils/BufferGeometryUtils.js";
import { STLLoader } from "three/examples/jsm/loaders/STLLoader.js";
// @ts-expect-error - threejs-webworker-3mf-loader has no type definitions
import { ThreeMFLoader } from "threejs-webworker-3mf-loader";
import { OBJLoader } from "three/examples/jsm/loaders/OBJLoader.js";
import { FileType } from "#lib/api/shared/blob_api";
import { isValidWorkerMessage } from "./parseModelWorkerMessage.js";

function convertGeometry(group: Group): BufferGeometry | null {
  const geometries: BufferGeometry[] = [];
  group.updateMatrixWorld(true);

  group.traverse((object: Object3D) => {
    if (object.type === "Mesh") {
      const mesh = object as Mesh;
      const clone = mesh.geometry.clone();
      clone.applyMatrix4(mesh.matrixWorld);
      geometries.push(clone.index ? clone.toNonIndexed() : clone);
    }
  });

  if (geometries.length === 0) {
    return null;
  }

  let merged: BufferGeometry;
  try {
    merged = mergeGeometries(geometries, false);
  } catch (error) {
    console.error("Error merging geometries:", error);
    return null;
  }

  geometries.forEach((geometry) => {
    geometry.dispose();
  });

  return merged;
}

export function loadModel(
  buffer: Uint8Array,
  fileType: FileType,
): BufferGeometry | null {
  let localResult;

  try {
    if (fileType === FileType.STL) {
      const loader = new STLLoader();
      localResult = loader.parse(buffer.buffer as ArrayBuffer);
    } else if (fileType === FileType.THREEMF) {
      const loader = new ThreeMFLoader();
      const result = loader.parse(buffer.buffer as ArrayBuffer);

      localResult = convertGeometry(result) || new BufferGeometry();
    } else if (fileType === FileType.OBJ) {
      const loader = new OBJLoader();
      // TODO: This is slow!
      const text = new TextDecoder("utf-8").decode(buffer);
      const result = loader.parse(text);

      localResult = convertGeometry(result) || new BufferGeometry();
    } else {
      console.error(
        "Unknown file type:",
        fileType,
        "available types:",
        Object.values(FileType),
      );
      localResult = null;
    }

    if (localResult) {
      localResult = toCreasedNormals(localResult, 0.1);
      localResult.center();
      localResult.rotateX(Math.PI / -2);
      localResult.computeBoundingSphere();
    }

    return localResult || null;
  } catch (error) {
    console.error(
      "Error in loadModel:",
      error,
      "for fileType:",
      fileType,
      "buffer length:",
      buffer.length,
    );
    return null;
  }
}

self.onmessage = async (e: MessageEvent<unknown>) => {
  if (!isValidWorkerMessage(e.data)) {
    return;
  }
  const { buffer, fileType } = e.data;

  try {
    const geometry = loadModel(buffer, fileType);

    if (geometry) {
      const attributes = geometry.attributes as Record<
        string,
        { array: { buffer: ArrayBufferLike }; count: number } | undefined
      >;
      if (attributes.position) {
        const position = attributes.position.array.buffer;
        const normal = attributes.normal?.array.buffer ?? null;

        const transferables = [position];
        if (normal) {
          transferables.push(normal);
        }

        self.postMessage(
          {
            success: true,
            geometry: {
              vertexCount: attributes.position.count,
              position: position,
              normal: normal,
            },
            error: null,
          },
          { transfer: transferables },
        );
      } else {
        // Geometry exists but has no position data (e.g., empty or unsupported)
        console.error(
          "Geometry parsed but has no position attributes for fileType:",
          fileType,
        );
        self.postMessage({
          success: false,
          geometry: null,
          error: `Model parsed but contains no geometry data (type: ${fileType})`,
        });
      }
    } else {
      console.error("loadModel returned null geometry for fileType:", fileType);
      const errorMsg = `Model format not supported or failed to parse (type: ${fileType}, buffer size: ${buffer.length})`;
      self.postMessage({
        success: false,
        geometry: null,
        error: errorMsg,
      });
    }
  } catch (error) {
    console.error("Worker error:", error, "for fileType:", fileType);
    const errorMsg = `Worker error: ${
      error instanceof Error ? error.message : String(error)
    } (type: ${fileType})`;
    self.postMessage({ success: false, geometry: null, error: errorMsg });
    throw error;
  }
};
