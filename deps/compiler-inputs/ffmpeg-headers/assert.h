/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations for the selected 32-bit ARM C interface only. */
#ifndef DIO_FFMPEG_ASSERT_H
#define DIO_FFMPEG_ASSERT_H
#include <stdlib.h>
#define static_assert _Static_assert
#ifdef NDEBUG
#define assert(x) ((void)0)
#else
#define assert(x) ((x) ? (void)0 : abort())
#endif
#endif
