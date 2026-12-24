/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations; only measured ABI storage is exposed. */
#ifndef DIO_FFMPEG_PTHREAD_H
#define DIO_FFMPEG_PTHREAD_H
#include <stddef.h>
#include <time.h>
typedef unsigned int pthread_t;
typedef struct { unsigned int words[2]; } pthread_mutex_t;
typedef struct { unsigned int words[2]; } pthread_cond_t;
typedef struct { unsigned int words[3]; } pthread_once_t;
typedef struct { unsigned int words[19]; } pthread_attr_t;
typedef struct { unsigned int words[8]; } pthread_mutexattr_t;
typedef struct { unsigned int words[8]; } pthread_condattr_t;
#define PTHREAD_MUTEX_INITIALIZER {{0x80000000U,0xffffffffU}}
#define PTHREAD_COND_INITIALIZER {{0xfffffffbU,0xffffffffU}}
#define PTHREAD_ONCE_INIT {{0,0x80000000U,0xffffffffU}}
#define PTHREAD_MUTEX_ERRORCHECK 1
int pthread_create(pthread_t *,const pthread_attr_t *,void *(*)(void *),void *);
int pthread_join(pthread_t,void **);
pthread_t pthread_self(void);
int pthread_setname_np(pthread_t,const char *);
int pthread_once(pthread_once_t *,void (*)(void));
int pthread_mutex_init(pthread_mutex_t *,const pthread_mutexattr_t *);
int pthread_mutex_destroy(pthread_mutex_t *);
int pthread_mutex_lock(pthread_mutex_t *);
int pthread_mutex_unlock(pthread_mutex_t *);
int pthread_mutexattr_init(pthread_mutexattr_t *);
int pthread_mutexattr_destroy(pthread_mutexattr_t *);
int pthread_mutexattr_settype(pthread_mutexattr_t *,int);
int pthread_cond_init(pthread_cond_t *,const pthread_condattr_t *);
int pthread_cond_destroy(pthread_cond_t *);
int pthread_cond_signal(pthread_cond_t *);
int pthread_cond_broadcast(pthread_cond_t *);
int pthread_cond_wait(pthread_cond_t *,pthread_mutex_t *);
int pthread_cond_timedwait(pthread_cond_t *,pthread_mutex_t *,const struct timespec *);
int pthread_attr_init(pthread_attr_t *);
int pthread_attr_destroy(pthread_attr_t *);
int pthread_attr_setstacksize(pthread_attr_t *,size_t);
#endif
