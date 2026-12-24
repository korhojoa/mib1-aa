/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations for the selected 32-bit ARM C interface only. */
#ifndef DIO_FFMPEG_ERRNO_H
#define DIO_FFMPEG_ERRNO_H
int *__get_errno_ptr(void);
#define errno (*__get_errno_ptr())
#define EPERM 1
#define ENOENT 2
#define EINTR 4
#define EIO 5
#define EAGAIN 11
#define ENOMEM 12
#define EACCES 13
#define EFAULT 14
#define EBUSY 16
#define EEXIST 17
#define EINVAL 22
#define ENOSPC 28
#define EPIPE 32
#define EDOM 33
#define ERANGE 34
#define ENOSYS 89
#define EILSEQ 88
#define EOVERFLOW 79
#define ENOTSUP 48
#define ETIMEDOUT 260
#endif
