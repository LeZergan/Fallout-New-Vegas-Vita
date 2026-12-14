/* SPDX-License-Identifier: GPL-3.0-or-later
 * Compiled into vitaGL where its version has no vglForceAllocAligned yet (tools/build_vitagl.sh):
 * GPU-mapped memory at an alignment of the caller's, as vglForceAlloc gives at vitaGL's own. */
#include "shared.h"

void *vglForceAllocAligned(uint32_t alignment, uint32_t size, uint8_t for_gpu) {
	return for_gpu ? gpu_alloc_mapped_aligned_for_gpu(alignment, size) : gpu_alloc_mapped_aligned_for_cpu(alignment, size);
}
