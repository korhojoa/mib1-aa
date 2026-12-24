/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations; only measured ABI storage is exposed. */
#ifndef DIO_FFMPEG_FCNTL_H
#define DIO_FFMPEG_FCNTL_H
#include <sys/types.h>
#define O_RDONLY 0
#define O_WRONLY 1
#define O_RDWR 2
#define O_APPEND 8
#define O_CREAT 256
#define O_TRUNC 512
#define O_EXCL 1024
#define O_CLOEXEC 8192
#define F_SETFD 2
#define FD_CLOEXEC 1
int open(const char *,int,...);
int fcntl(int,int,...);
#endif
