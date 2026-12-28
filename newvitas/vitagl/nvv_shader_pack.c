/* the port. SPDX-License-Identifier: GPL-3.0-or-later
 * The compiled shaders a start needs, in one file. vitaGL keeps each in a file of its own: some
 * hundred openings, 1.5 to 4.5 s of every start while the rest of the boot reads the card too
 * (real Vita, 2026-12-24). A shader the pack lacks is read from its own file as before; when the
 * start is over (nvv_shader_pack_done) a pack of exactly what this start used is written if
 * anything was missing. A pack that is damaged is not used and made anew.
 * The program brings a pack of its own (app0:shaders.pack, tools/shader_pack.py): with it a first
 * start compiles nothing, which took 50 s behind a bar that stood still, and needs no shader
 * compiler on the console (2026-12-28). The card's is asked for what that one lacks.
 *
 * File: head, then `count` entries, then the shaders. */
#include "shared.h"
#define XXH_NAMESPACE VITAGL_
#include "utils/xxhash_utils.h"

#define PACK_MAGIC 0x5053564Eu /* "NVSP" */
#define PACK_VERSION 1u
#define PACK_MOST 512u
#define PACK_BYTES (8u << 20)
#define OURS "app0:shaders.pack"

typedef struct { uint32_t magic, version, count, bytes; uint64_t sum; } pack_head;
typedef struct { uint64_t hash; uint32_t kind, at, size, pad; } pack_entry;

static uint8_t *pack;            /* the card's file as read, checked */
static uint32_t packed;          /* its shaders */
static uint8_t *ours;            /* the program's own */
static uint32_t ours_packed;
static int card_read;
static pack_entry used[PACK_MOST]; /* this start's; `at` is unused */
static void *held[PACK_MOST];    /* their bytes when they came from files of their own */
static uint32_t uses, fresh;
static int state;                /* 0 not read yet, 1 at work, 2 done or not to be used */

static void pack_name(char *to, const char *end) { sprintf(to, "%s/all.%s", vgl_shader_cache_path, end); }

static void *whole_file(const char *name, size_t most, size_t *size) {
	SceUID f = sceIoOpen(name, SCE_O_RDONLY, 0777);
	if (f < 0) return NULL;
	SceOff n = sceIoLseek(f, 0, SCE_SEEK_END);
	sceIoLseek(f, 0, SCE_SEEK_SET);
	void *b = n > 0 && n <= (SceOff)most ? vglMalloc((size_t)n) : NULL;
	size_t got = 0;
	while (b && got < (size_t)n) {
		int r = sceIoRead(f, (uint8_t *)b + got, (size_t)n - got);
		if (r <= 0) break;
		got += r;
	}
	sceIoClose(f);
	if (b && got != (size_t)n) { vgl_free(b); b = NULL; }
	*size = got;
	return b;
}

/* A pack's bytes when it is whole; the sum of the program's own is 0: its package was checked. */
static uint8_t *pack_read(const char *name, int is_ours, uint32_t *shaders) {
	size_t n = 0;
	uint8_t *b = whole_file(name, PACK_BYTES, &n);
	if (!b) return NULL;
	const pack_head *h = (const pack_head *)b;
	int good = n >= sizeof(*h) && h->magic == PACK_MAGIC && h->version == PACK_VERSION && h->count <= PACK_MOST && h->bytes == n
		&& n >= sizeof(*h) + h->count * sizeof(pack_entry) && ((is_ours && !h->sum) || h->sum == XXH3_64bits(b + sizeof(*h), n - sizeof(*h)));
	const pack_entry *e = (const pack_entry *)(b + sizeof(*h));
	for (uint32_t i = 0; good && i < h->count; i++) good = e[i].at <= n && e[i].size <= n - e[i].at;
	if (!good) { vgl_free(b); return NULL; }
	*shaders = h->count;
	return b;
}

static void card_open(void) {
	char name[300];
	if (card_read) return;
	card_read = 1;
	pack_name(name, "pack");
	pack = pack_read(name, 0, &packed);
}

static void note(uint32_t kind, uint64_t hash, void *own, uint32_t size) {
	for (uint32_t i = 0; i < uses; i++) if (used[i].hash == hash && used[i].kind == kind) { if (own) vgl_free(own); return; }
	if (uses == PACK_MOST) { if (own) vgl_free(own); return; }
	used[uses] = (pack_entry){ hash, kind, 0, size, 0 };
	held[uses++] = own;
	if (own) fresh++;
}

static const uint8_t *in(const uint8_t *b, uint32_t count, uint32_t kind, uint64_t hash, uint32_t *size) {
	const pack_entry *e = b ? (const pack_entry *)(b + sizeof(pack_head)) : NULL;
	for (uint32_t i = 0; b && i < count; i++) if (e[i].hash == hash && e[i].kind == kind) { *size = e[i].size; return b + e[i].at; }
	return NULL;
}

static const uint8_t *in_pack(uint32_t kind, uint64_t hash, uint32_t *size) {
	const uint8_t *b = in(ours, ours_packed, kind, hash, size);
	if (b) return b;
	card_open();
	return in(pack, packed, kind, hash, size);
}

static void *copy_of(const uint8_t *from, uint32_t n, size_t *size) {
	void *b = vglMalloc(n);
	if (b) { sceClibMemcpy(b, from, n); *size = n; }
	return b;
}

/* A compiled shader's bytes (vgl_free them), NULL when it is not in the program and was never compiled here. */
void *nvv_shader_read(const char *fname, char kind, uint64_t hash, size_t *size) {
	uint32_t n = 0;
	if (state == 0) { state = 1; ours = pack_read(OURS, 1, &ours_packed); }
	if (state == 1) {
		const uint8_t *from = in_pack(kind, hash, &n);
		void *b = from ? copy_of(from, n, size) : NULL;
		if (b) { note(kind, hash, NULL, n); return b; }
	} else {
		/* In play: a setting put on for the first time. */
		uint32_t count = 0;
		uint8_t *all = pack_read(OURS, 1, &count);
		const uint8_t *from = in(all, count, kind, hash, &n);
		void *b = from ? copy_of(from, n, size) : NULL;
		if (all) vgl_free(all);
		if (b) return b;
	}
	void *b = whole_file(fname, PACK_BYTES, size);
	if (b && state == 1) {
		void *own = vglMalloc(*size);
		if (own) { sceClibMemcpy(own, b, *size); note(kind, hash, own, *size); }
	}
	return b;
}

/* The start is over: writes the pack when this start read a shader it lacked, and lets go of the
 * memory. How many shaders came from the pack, and how many from files of their own (negative
 * when the pack could not be written). */
void nvv_shader_pack_done(int *from_pack, int *from_files) {
	*from_pack = uses - fresh;
	*from_files = fresh;
	if (state != 1) return;
	state = 2;
	if (fresh) {
		uint32_t at = sizeof(pack_head) + uses * sizeof(pack_entry), total = at;
		for (uint32_t i = 0; i < uses; i++) total += used[i].size;
		uint8_t *b = total <= PACK_BYTES ? vglMalloc(total) : NULL;
		int good = 0;
		if (b) {
			for (uint32_t i = 0; i < uses; i++) {
				uint32_t n;
				const void *from = held[i] ? held[i] : in_pack(used[i].kind, used[i].hash, &n);
				sceClibMemcpy(b + at, from, used[i].size);
				used[i].at = at;
				at += used[i].size;
			}
			sceClibMemcpy(b + sizeof(pack_head), used, uses * sizeof(pack_entry));
			pack_head h = { PACK_MAGIC, PACK_VERSION, uses, total, XXH3_64bits(b + sizeof(pack_head), total - sizeof(pack_head)) };
			sceClibMemcpy(b, &h, sizeof(h));
			char tmp[300], name[300];
			pack_name(tmp, "tmp");
			pack_name(name, "pack");
			SceUID f = sceIoOpen(tmp, SCE_O_CREAT | SCE_O_WRONLY | SCE_O_TRUNC, 0777);
			if (f >= 0) {
				good = sceIoWrite(f, b, total) == (int)total;
				good = sceIoClose(f) >= 0 && good;
				if (good) { sceIoRemove(name); good = sceIoRename(tmp, name) >= 0; }
				else sceIoRemove(tmp);
			}
			vgl_free(b);
		}
		if (!good) *from_files = -*from_files;
	}
	for (uint32_t i = 0; i < uses; i++) if (held[i]) { vgl_free(held[i]); held[i] = NULL; }
	if (pack) { vgl_free(pack); pack = NULL; packed = 0; }
	if (ours) { vgl_free(ours); ours = NULL; ours_packed = 0; }
}
