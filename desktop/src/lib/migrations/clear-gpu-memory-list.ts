import { CONFIG_KEYS } from '~/lib/config-keys'
import { deleteConfig } from '~/lib/config-store'

/**
 * Up to 3.4.0 a shortage of system memory on a long file was taken for the GPU's, and the model ran
 * on the CPU from then on. An entry is only a path, so the wrong ones cannot be picked out and all
 * go. A model the GPU really has no room for falls back once more and is remembered again.
 *
 * Safe only together with the queue remembering nothing but the engine's `gpu_out_of_memory`: in a
 * build without that the wrong entries would come back.
 */
export function clearGpuMemoryList() {
	deleteConfig(CONFIG_KEYS.gpuOutOfMemoryModels)
}
