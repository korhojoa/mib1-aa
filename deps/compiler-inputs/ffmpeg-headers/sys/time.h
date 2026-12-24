/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations for the selected 32-bit ARM C interface only. */
#ifndef DIO_FFMPEG_SYS_TIME_H
#define DIO_FFMPEG_SYS_TIME_H
#include <time.h>
struct timeval { time_t tv_sec; long tv_usec; };
int gettimeofday(struct timeval *,void *);
#endif
