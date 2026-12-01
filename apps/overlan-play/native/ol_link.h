#ifndef OL_LINK_H
#define OL_LINK_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct OlLink OlLink;

OlLink* ol_link_new(const char* rom, int players);
void ol_link_free(OlLink* link);
void ol_link_set_keys(OlLink* link, int player, uint32_t keys);
void ol_link_run_frame(OlLink* link);
/* 240x160 pixels, 0xAABBGGRR. */
const uint32_t* ol_link_video(OlLink* link, int player);
/* Stereo frames at 32768 Hz. */
size_t ol_link_audio(OlLink* link, int player, int16_t* out, size_t frames);
size_t ol_link_state_size(OlLink* link);
bool ol_link_save(OlLink* link, void* buffer);
bool ol_link_load(OlLink* link, const void* buffer);
uint64_t ol_link_hash(OlLink* link);
/* Puts a cartridge save into GBA `player` (before its first frame). */
bool ol_link_set_save(OlLink* link, int player, const void* data, size_t size);
/* Copies GBA `player`'s cartridge save into `out` (up to `max` bytes);
 * returns its size, 0 when it has none. */
size_t ol_link_get_save(OlLink* link, int player, void* out, size_t max);
/* Starts every GBA's real-time clock at `unix_ms` (it then follows the
 * emulated time, so it is the same on every PC). */
void ol_link_set_clock(OlLink* link, int64_t unix_ms);

#endif
