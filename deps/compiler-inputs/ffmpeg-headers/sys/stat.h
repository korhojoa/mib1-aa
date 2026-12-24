/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations; only measured ABI storage is exposed. */
#ifndef DIO_FFMPEG_SYS_STAT_H
#define DIO_FFMPEG_SYS_STAT_H
#include <sys/types.h>
/* Only st_size is consumed. The remaining ABI storage is not interpreted. */
struct stat { unsigned char before_size[8]; long st_size; unsigned char after_size[60]; };
_Static_assert(sizeof(struct stat)==72,"stat ABI size");
_Static_assert(offsetof(struct stat,st_size)==8,"stat size offset");
int fstat(int,struct stat *);
#endif
