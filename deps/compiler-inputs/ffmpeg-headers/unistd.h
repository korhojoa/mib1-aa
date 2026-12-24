/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations for the selected 32-bit ARM C interface only. */
#ifndef DIO_FFMPEG_UNISTD_H
#define DIO_FFMPEG_UNISTD_H
#include <sys/types.h>
ssize_t read(int,void *,size_t);
ssize_t write(int,const void *,size_t);
int close(int);
int isatty(int);
pid_t getpid(void);
unsigned sleep(unsigned);
#endif
