/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations for the 32-bit file-offset interface. */
#ifndef DIO_FFMPEG_SYS_MMAN_H
#define DIO_FFMPEG_SYS_MMAN_H
#include <sys/types.h>
#define PROT_READ 0x100
#define PROT_WRITE 0x200
#define MAP_PRIVATE 2
#define MAP_FAILED ((void *)-1)
void *mmap(void *,size_t,int,int,int,off_t);
int munmap(void *,size_t);
#endif
