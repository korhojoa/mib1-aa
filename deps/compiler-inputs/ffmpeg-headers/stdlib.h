/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations for the selected 32-bit ARM C interface only. */
#ifndef DIO_FFMPEG_STDLIB_H
#define DIO_FFMPEG_STDLIB_H
#include <stddef.h>
#define EXIT_SUCCESS 0
#define EXIT_FAILURE 1
#define RAND_MAX 32767
typedef struct { int quot, rem; } div_t;
typedef struct { long quot, rem; } ldiv_t;
void *malloc(size_t);
void *calloc(size_t,size_t);
void *realloc(void *,size_t);
void free(void *);
int posix_memalign(void **,size_t,size_t);
void abort(void) __attribute__((noreturn));
void exit(int) __attribute__((noreturn));
char *getenv(const char *);
int atoi(const char *);
long strtol(const char *,char **,int);
unsigned long strtoul(const char *,char **,int);
long long strtoll(const char *,char **,int);
unsigned long long strtoull(const char *,char **,int);
double strtod(const char *,char **);
float strtof(const char *,char **);
int abs(int);
long labs(long);
long long llabs(long long);
div_t div(int,int);
ldiv_t ldiv(long,long);
void qsort(void *,size_t,size_t,int (*)(const void *,const void *));
void *bsearch(const void *,const void *,size_t,size_t,int (*)(const void *,const void *));
int rand(void);
void srand(unsigned);
int mkstemp(char *);
#endif
