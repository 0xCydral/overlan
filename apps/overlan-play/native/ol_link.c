/* Overlan link: several GBAs in one program, joined by a deterministic
 * link cable.
 *
 * Everything runs on the caller's thread in a fixed order, so the same
 * buttons always give the same result on every PC. The first GBA (the one
 * that clocks the cable) always runs a short slice ahead; the others then
 * catch up to the same cycle. A transfer the first GBA starts at cycle T is
 * latched by every GBA when its own clock reaches T, and ends for every GBA
 * at T plus the transfer time, exactly as on hardware. */
#include "ol_link.h"

#include <stdlib.h>
#include <string.h>

#include <mgba/core/blip_buf.h>
#include <mgba/core/core.h>
#include <mgba/core/log.h>
#include <mgba/gba/core.h>
#include <mgba/internal/gba/gba.h>
#include <mgba/internal/gba/io.h>
#include <mgba/internal/gba/savedata.h>
#include <mgba/internal/gba/sio.h>
#include <mgba-util/vfs.h>

#define OL_MAX 4
#define OL_WIDTH 240
#define OL_HEIGHT 160
#define OL_RATE 32768
/* The first GBA runs at most this many cycles ahead of the others. */
#define OL_SLICE 256
/* Largest cartridge save memory kept in a state (128 KiB flash). */
#define OL_SAVEDATA_MAX (128 * 1024)
/* The cartridge clock's start until the game says otherwise: 2026-01-01. */
#define OL_DEFAULT_EPOCH_MS 1767225600000LL

struct OlLink;

struct OlNode {
	struct GBASIODriver d;
	struct OlLink* link;
	int id;
	struct mTimingEvent latch;
	struct mTimingEvent finish;
	struct mTimingEvent sync;
};

/* Everything about the cable that a state must carry. */
struct OlCable {
	uint32_t active;
	uint32_t multi;
	uint64_t start;
	uint64_t end;
	uint32_t latched; /* bit per GBA that put its word on the cable */
	uint32_t done;    /* bit per GBA that received the result */
	uint32_t data[OL_MAX];
	uint32_t result[OL_MAX];
	/* Each GBA's clock in cycles since power-on (mGBA's own one is 32-bit). */
	uint64_t clock[OL_MAX];
	uint32_t last[OL_MAX];
	/* Each GBA's live SIOCNT and RCNT: the cable changes them behind the
	 * CPU's back, and mGBA's state only keeps what the CPU last wrote. */
	uint16_t siocnt[OL_MAX];
	uint16_t rcnt[OL_MAX];
};

struct OlLink {
	int players;
	struct mCore* cores[OL_MAX];
	struct OlNode nodes[OL_MAX];
	color_t* video[OL_MAX];
	struct OlCable cable;
};

static struct GBA* gba_of(struct OlLink* link, int id) {
	return (struct GBA*) link->cores[id]->board;
}

static uint64_t now_of(struct OlLink* link, int id) {
	struct OlCable* c = &link->cable;
	uint32_t cycles = (uint32_t) mTimingCurrentTime(&gba_of(link, id)->timing);
	/* mGBA's count can step back a few cycles mid-event: never go backwards. */
	int32_t step = (int32_t) (cycles - c->last[id]);
	if (step > 0) {
		c->clock[id] += (uint32_t) step;
		c->last[id] = cycles;
	}
	return c->clock[id];
}

static int32_t until(struct OlLink* link, int id, uint64_t when) {
	uint64_t now = now_of(link, id);
	return when > now ? (int32_t) (when - now) : 0;
}

static bool all_in_mode(struct OlLink* link, enum GBASIOMode mode) {
	for (int i = 0; i < link->players; ++i) {
		if (gba_of(link, i)->sio.mode != mode) {
			return false;
		}
	}
	return true;
}

static void deschedule(struct mTiming* timing, struct mTimingEvent* event) {
	if (mTimingIsScheduled(timing, event)) {
		mTimingDeschedule(timing, event);
	}
}

/* This GBA puts its word on the cable (at the transfer's first cycle). */
static void latch(struct OlLink* link, int id) {
	struct OlCable* c = &link->cable;
	if (!c->active || (c->latched & (1u << id))) {
		return;
	}
	struct GBA* gba = gba_of(link, id);
	if (c->multi) {
		c->data[id] = gba->memory.io[REG_SIOMLT_SEND >> 1];
		gba->sio.siocnt = GBASIOMultiplayerFillBusy(gba->sio.siocnt);
		gba->sio.rcnt &= ~1;
	} else if (gba->sio.mode == SIO_NORMAL_8) {
		c->data[id] = gba->memory.io[REG_SIODATA8 >> 1] & 0xFF;
	} else {
		c->data[id] = gba->memory.io[REG_SIODATA32_LO >> 1] | ((uint32_t) gba->memory.io[REG_SIODATA32_HI >> 1] << 16);
	}
	c->latched |= 1u << id;
	if (c->latched == (1u << link->players) - 1) {
		memcpy(c->result, c->data, sizeof(c->result));
	}
}

/* The transfer ends for this GBA: the words arrive and it is told. */
static void finish(struct OlLink* link, int id) {
	struct OlCable* c = &link->cable;
	if (!c->active || (c->done & (1u << id))) {
		return;
	}
	latch(link, id);
	struct GBA* gba = gba_of(link, id);
	struct GBASIO* sio = &gba->sio;
	if (c->multi) {
		gba->memory.io[REG_SIOMULTI0 >> 1] = (uint16_t) c->result[0];
		gba->memory.io[REG_SIOMULTI1 >> 1] = (uint16_t) c->result[1];
		gba->memory.io[REG_SIOMULTI2 >> 1] = (uint16_t) c->result[2];
		gba->memory.io[REG_SIOMULTI3 >> 1] = (uint16_t) c->result[3];
		sio->rcnt |= 1;
		sio->siocnt = GBASIOMultiplayerClearBusy(sio->siocnt);
		sio->siocnt = GBASIOMultiplayerSetId(sio->siocnt, id);
		if (GBASIOMultiplayerIsIrq(sio->siocnt)) {
			GBARaiseIRQ(gba, GBA_IRQ_SIO, 0);
		}
	} else if (GBASIONormalIsStart(sio->siocnt)) {
		/* Normal mode: each GBA gets what the one before it sent. */
		uint32_t in = id ? c->result[id - 1] : 0xFFFFFFFF;
		if (sio->mode == SIO_NORMAL_8) {
			gba->memory.io[REG_SIODATA8 >> 1] = (uint16_t) (in & 0xFF);
		} else {
			gba->memory.io[REG_SIODATA32_LO >> 1] = (uint16_t) in;
			gba->memory.io[REG_SIODATA32_HI >> 1] = (uint16_t) (in >> 16);
		}
		sio->siocnt = GBASIONormalClearStart(sio->siocnt);
		if (GBASIONormalIsIrq(sio->siocnt)) {
			GBARaiseIRQ(gba, GBA_IRQ_SIO, 0);
		}
	}
	c->done |= 1u << id;
	if (c->done == (1u << link->players) - 1) {
		c->active = 0;
	}
}

static void on_latch(struct mTiming* timing, void* context, uint32_t cyclesLate) {
	(void) timing;
	(void) cyclesLate;
	struct OlNode* node = context;
	latch(node->link, node->id);
}

static void on_finish(struct mTiming* timing, void* context, uint32_t cyclesLate) {
	(void) timing;
	(void) cyclesLate;
	struct OlNode* node = context;
	finish(node->link, node->id);
}

/* Multiplayer status bits a game reads without writing first: whether it
 * is the parent and whether every GBA on the cable is in multiplayer mode
 * (the SD line). Kept current every slice. */
static void refresh(struct OlLink* link, int id) {
	struct GBASIO* sio = &gba_of(link, id)->sio;
	if (sio->mode != SIO_MULTI) {
		return;
	}
	bool ready = link->players > 1 && all_in_mode(link, SIO_MULTI);
	sio->siocnt = GBASIOMultiplayerSetSlave(sio->siocnt, id > 0);
	sio->siocnt = GBASIOMultiplayerSetReady(sio->siocnt, ready);
}

static void on_sync(struct mTiming* timing, void* context, uint32_t cyclesLate) {
	(void) cyclesLate;
	struct OlNode* node = context;
	gba_of(node->link, node->id)->earlyExit = true;
	refresh(node->link, node->id);
	uint64_t now = now_of(node->link, node->id);
	mTimingSchedule(timing, &node->sync, (int32_t) (OL_SLICE - now % OL_SLICE));
}

/* Puts this GBA's cable events in place (after a reset, a new transfer or
 * a loaded state). They follow the link's own clock, so they always land
 * on the same cycles. */
static void arm(struct OlLink* link, int id) {
	struct OlNode* node = &link->nodes[id];
	struct mTiming* timing = &gba_of(link, id)->timing;
	struct OlCable* c = &link->cable;
	deschedule(timing, &node->sync);
	deschedule(timing, &node->latch);
	deschedule(timing, &node->finish);
	uint64_t now = now_of(link, id);
	mTimingSchedule(timing, &node->sync, (int32_t) (OL_SLICE - now % OL_SLICE));
	if (!c->active) {
		return;
	}
	if (!(c->latched & (1u << id))) {
		if (now >= c->start) {
			latch(link, id);
		} else {
			mTimingSchedule(timing, &node->latch, until(link, id, c->start));
		}
	}
	if (!(c->done & (1u << id))) {
		mTimingSchedule(timing, &node->finish, until(link, id, c->end));
	}
}

/* The first GBA starts a transfer now. */
static void start_transfer(struct OlLink* link, bool multi, int32_t cycles) {
	struct OlCable* c = &link->cable;
	/* Anything still pending from the last one is due by now. */
	for (int i = 0; i < link->players; ++i) {
		finish(link, i);
	}
	c->active = 1;
	c->multi = multi;
	c->start = now_of(link, 0);
	c->end = c->start + (uint64_t) cycles;
	c->latched = 0;
	c->done = 0;
	for (int i = 0; i < OL_MAX; ++i) {
		c->data[i] = 0xFFFFFFFF;
	}
	latch(link, 0);
	for (int i = 0; i < link->players; ++i) {
		arm(link, i);
	}
}

static bool node_load(struct GBASIODriver* driver) {
	struct OlNode* node = (struct OlNode*) driver;
	struct GBASIO* sio = driver->p;
	if (sio->mode == SIO_MULTI) {
		refresh(node->link, node->id);
		if (node->id) {
			sio->rcnt |= 4;
		} else {
			sio->rcnt &= ~4;
		}
	}
	return true;
}

static uint16_t node_write(struct GBASIODriver* driver, uint32_t address, uint16_t value) {
	struct OlNode* node = (struct OlNode*) driver;
	struct OlLink* link = node->link;
	struct GBASIO* sio = driver->p;
	if (address != REG_SIOCNT) {
		return value;
	}
	bool busy = link->cable.active && !(link->cable.done & (1u << node->id));
	if (sio->mode == SIO_MULTI) {
		bool ready = link->players > 1 && all_in_mode(link, SIO_MULTI);
		uint16_t status = sio->siocnt;
		status = GBASIOMultiplayerSetSlave(status, node->id > 0);
		status = GBASIOMultiplayerSetReady(status, ready);
		bool start = (value & 0x0080) != 0;
		value &= 0xFF03;
		value |= status & 0x00FC;
		if (!node->id && start && ready && !busy) {
			int baud = GBASIOMultiplayerGetBaud(value);
			start_transfer(link, true, GBASIOCyclesPerTransfer[baud][link->players - 1]);
			busy = true;
		}
		if (busy && link->cable.multi) {
			value |= 0x0080;
		} else {
			value &= ~0x0080;
		}
		return value;
	}
	/* Normal 8/32-bit: the first GBA clocks the chain. */
	value &= 0xFF8B;
	value = node->id ? GBASIONormalSetSi(value, 1) : GBASIONormalClearSi(value);
	if (!node->id && (value & 0x0081) == 0x0081 && !busy && link->players > 1) {
		int32_t cycles = (value & 2) ? 8 * 8 : 64 * 8;
		if (sio->mode == SIO_NORMAL_32) {
			cycles *= 4;
		}
		sio->siocnt = value; /* the start bit must be seen when it ends */
		start_transfer(link, false, cycles);
	}
	return value;
}

/* mGBA logs every DMA and BIOS call: far too much to keep. */
static void quiet_log(struct mLogger* logger, int category, enum mLogLevel level, const char* format, va_list args) {
	(void) logger;
	(void) category;
	(void) level;
	(void) format;
	(void) args;
}

static struct mLogger quiet = { .log = quiet_log, .filter = NULL };

OlLink* ol_link_new(const char* rom, int players) {
	mLogSetDefaultLogger(&quiet);
	if (players < 1 || players > OL_MAX) {
		return NULL;
	}
	OlLink* link = calloc(1, sizeof(*link));
	if (!link) {
		return NULL;
	}
	link->players = players;
	for (int i = 0; i < players; ++i) {
		struct mCore* core = GBACoreCreate();
		if (!core || !core->init(core)) {
			ol_link_free(link);
			return NULL;
		}
		link->cores[i] = core;
		mCoreInitConfig(core, NULL);
		link->video[i] = calloc(OL_WIDTH * OL_HEIGHT, sizeof(color_t));
		core->setVideoBuffer(core, link->video[i], OL_WIDTH);
		core->setAudioBufferSize(core, 2048);
		blip_set_rates(core->getAudioChannel(core, 0), core->frequency(core), OL_RATE);
		blip_set_rates(core->getAudioChannel(core, 1), core->frequency(core), OL_RATE);
		struct VFile* vf = VFileOpen(rom, O_RDONLY);
		if (!vf || !core->loadROM(core, vf)) {
			ol_link_free(link);
			return NULL;
		}
		/* No battery save file: every PC starts from the same blank save
		 * (or the same saves handed over with ol_link_set_save). */
		core->loadTemporarySave(core, VFileMemChunk(NULL, 0));
		/* A cartridge clock that follows emulated time, not the PC's. */
		core->rtc.override = RTC_FAKE_EPOCH;
		core->rtc.value = OL_DEFAULT_EPOCH_MS;

		struct OlNode* node = &link->nodes[i];
		node->link = link;
		node->id = i;
		node->d.load = node_load;
		node->d.writeRegister = node_write;
		node->latch = (struct mTimingEvent) { .context = node, .name = "Overlan link latch", .callback = on_latch, .priority = 0x80 };
		node->finish = (struct mTimingEvent) { .context = node, .name = "Overlan link finish", .callback = on_finish, .priority = 0x81 };
		node->sync = (struct mTimingEvent) { .context = node, .name = "Overlan link sync", .callback = on_sync, .priority = 0xF0 };
	}
	for (int i = 0; i < players; ++i) {
		link->cores[i]->reset(link->cores[i]);
		struct GBA* gba = gba_of(link, i);
		/* mGBA skips loops it guesses are idle, with guesses a state does
		 * not keep: a replay could take another path. Run every cycle. */
		gba->idleOptimization = IDLE_LOOP_IGNORE;
		if (players > 1) {
			GBASIOSetDriver(&gba->sio, &link->nodes[i].d, SIO_MULTI);
			GBASIOSetDriver(&gba->sio, &link->nodes[i].d, SIO_NORMAL_32);
			arm(link, i);
		}
	}
	return link;
}

void ol_link_free(OlLink* link) {
	if (!link) {
		return;
	}
	for (int i = 0; i < OL_MAX; ++i) {
		if (link->cores[i]) {
			link->cores[i]->deinit(link->cores[i]);
		}
		free(link->video[i]);
	}
	free(link);
}

void ol_link_set_keys(OlLink* link, int player, uint32_t keys) {
	if (player >= 0 && player < link->players) {
		link->cores[player]->setKeys(link->cores[player], keys);
	}
}

void ol_link_run_frame(OlLink* link) {
	if (link->players == 1) {
		link->cores[0]->runFrame(link->cores[0]);
		return;
	}
	uint32_t start[OL_MAX];
	for (int i = 0; i < link->players; ++i) {
		start[i] = link->cores[i]->frameCounter(link->cores[i]);
	}
	for (;;) {
		bool running = false;
		/* The first GBA leads by one slice; the others catch up to it. */
		/* (Once it has finished its frame, the next one still running leads.) */
		int lead = 0;
		while (lead < link->players - 1 && link->cores[lead]->frameCounter(link->cores[lead]) != start[lead]) {
			++lead;
		}
		uint64_t boundary = (now_of(link, lead) / OL_SLICE + 1) * OL_SLICE;
		for (int i = 0; i < link->players; ++i) {
			struct mCore* core = link->cores[i];
			while (core->frameCounter(core) == start[i] && now_of(link, i) < boundary) {
				core->runLoop(core);
			}
			if (core->frameCounter(core) == start[i]) {
				running = true;
			}
		}
		if (!running) {
			break;
		}
	}
}

const uint32_t* ol_link_video(OlLink* link, int player) {
	return (const uint32_t*) link->video[player];
}

size_t ol_link_audio(OlLink* link, int player, int16_t* out, size_t frames) {
	struct mCore* core = link->cores[player];
	blip_t* left = core->getAudioChannel(core, 0);
	blip_t* right = core->getAudioChannel(core, 1);
	int avail = blip_samples_avail(left);
	if ((size_t) avail > frames) {
		avail = (int) frames;
	}
	blip_read_samples(left, out, avail, true);
	blip_read_samples(right, out + 1, avail, true);
	/* The other GBAs are not heard here: drop their sound. */
	for (int i = 0; i < link->players; ++i) {
		if (i != player) {
			blip_clear(link->cores[i]->getAudioChannel(link->cores[i], 0));
			blip_clear(link->cores[i]->getAudioChannel(link->cores[i], 1));
		}
	}
	return (size_t) avail;
}

/* A state is the cable, then for each GBA its mGBA state and its cartridge
 * save memory (which mGBA's states leave out, but games write mid-play). */
size_t ol_link_state_size(OlLink* link) {
	size_t size = sizeof(struct OlCable);
	for (int i = 0; i < link->players; ++i) {
		size += link->cores[i]->stateSize(link->cores[i]);
		size += sizeof(uint32_t) + OL_SAVEDATA_MAX;
	}
	return size;
}

bool ol_link_save(OlLink* link, void* buffer) {
	for (int i = 0; i < link->players; ++i) {
		link->cable.siocnt[i] = gba_of(link, i)->sio.siocnt;
		link->cable.rcnt[i] = gba_of(link, i)->sio.rcnt;
	}
	uint8_t* out = buffer;
	memcpy(out, &link->cable, sizeof(struct OlCable));
	out += sizeof(struct OlCable);
	for (int i = 0; i < link->players; ++i) {
		struct mCore* core = link->cores[i];
		if (!core->saveState(core, out)) {
			return false;
		}
		out += core->stateSize(core);
		void* sram = NULL;
		size_t size = core->savedataClone(core, &sram);
		uint32_t stored = size <= OL_SAVEDATA_MAX ? (uint32_t) size : 0;
		memcpy(out, &stored, sizeof(stored));
		if (stored) {
			memcpy(out + sizeof(stored), sram, stored);
		}
		free(sram);
		out += sizeof(stored) + OL_SAVEDATA_MAX;
	}
	return true;
}

bool ol_link_load(OlLink* link, const void* buffer) {
	const uint8_t* in = buffer;
	memcpy(&link->cable, in, sizeof(struct OlCable));
	in += sizeof(struct OlCable);
	for (int i = 0; i < link->players; ++i) {
		struct mCore* core = link->cores[i];
		const uint8_t* state = in;
		in += core->stateSize(core);
		uint32_t stored;
		memcpy(&stored, in, sizeof(stored));
		const uint8_t* sram = in + sizeof(stored);
		in += sizeof(stored) + OL_SAVEDATA_MAX;
		if (!core->loadState(core, state)) {
			return false;
		}
		if (!stored) {
			continue;
		}
		/* Copy the save memory back in place: replacing it would reset the
		 * flash chip's command state the mGBA state just restored. */
		struct GBASavedata* savedata = &gba_of(link, i)->memory.savedata;
		if (savedata->data && GBASavedataSize(savedata) == stored) {
			memcpy(savedata->data, sram, stored);
		} else {
			core->savedataRestore(core, sram, stored, false);
			if (!core->loadState(core, state)) {
				return false;
			}
		}
	}
	if (link->players > 1) {
		for (int i = 0; i < link->players; ++i) {
			gba_of(link, i)->sio.siocnt = link->cable.siocnt[i];
			gba_of(link, i)->sio.rcnt = link->cable.rcnt[i];
			arm(link, i);
		}
	}
	return true;
}

bool ol_link_set_save(OlLink* link, int player, const void* data, size_t size) {
	if (player < 0 || player >= link->players || !data || !size || size > OL_SAVEDATA_MAX) {
		return false;
	}
	struct mCore* core = link->cores[player];
	return core->savedataRestore(core, data, size, true);
}

size_t ol_link_get_save(OlLink* link, int player, void* out, size_t max) {
	if (player < 0 || player >= link->players) {
		return 0;
	}
	struct mCore* core = link->cores[player];
	void* sram = NULL;
	size_t size = core->savedataClone(core, &sram);
	if (size > max) {
		size = 0;
	}
	if (size) {
		memcpy(out, sram, size);
	}
	free(sram);
	return size;
}

void ol_link_set_clock(OlLink* link, int64_t unix_ms) {
	for (int i = 0; i < link->players; ++i) {
		link->cores[i]->rtc.override = RTC_FAKE_EPOCH;
		link->cores[i]->rtc.value = unix_ms;
	}
}

uint64_t ol_link_hash(OlLink* link) {
	/* FNV-1a over every GBA's work RAM: what the games compute. */
	uint64_t hash = 0xcbf29ce484222325ull;
	for (int i = 0; i < link->players; ++i) {
		struct GBA* gba = gba_of(link, i);
		const uint8_t* ram[2] = { (const uint8_t*) gba->memory.wram, (const uint8_t*) gba->memory.iwram };
		size_t size[2] = { 256 * 1024, 32 * 1024 };
		for (int r = 0; r < 2; ++r) {
			for (size_t b = 0; b < size[r]; ++b) {
				hash ^= ram[r][b];
				hash *= 0x100000001b3ull;
			}
		}
	}
	return hash;
}
