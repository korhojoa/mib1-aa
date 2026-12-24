/* SPDX-License-Identifier: GPL-3.0-only */
/* Independent declarations for the selected 32-bit ARM C interface only. */
#ifndef DIO_FFMPEG_STDIO_H
#define DIO_FFMPEG_STDIO_H
#include <stddef.h>
#include <stdarg.h>
typedef struct QnxOpaqueFile FILE;
extern FILE _Stdin, _Stdout, _Stderr;
#define stdin (&_Stdin)
#define stdout (&_Stdout)
#define stderr (&_Stderr)
#define EOF (-1)
#define SEEK_SET 0
#define SEEK_CUR 1
#define SEEK_END 2
#define BUFSIZ 1024
int snprintf(char *,size_t,const char *,...);
int vsnprintf(char *,size_t,const char *,va_list);
int printf(const char *,...);
int fprintf(FILE *,const char *,...);
int vfprintf(FILE *,const char *,va_list);
int sscanf(const char *,const char *,...);
FILE *fopen(const char *,const char *);
int fclose(FILE *);
int fflush(FILE *);
int fputs(const char *,FILE *);
int fputc(int,FILE *);
size_t fread(void *,size_t,size_t,FILE *);
size_t fwrite(const void *,size_t,size_t,FILE *);
int fseek(FILE *,long,int);
long ftell(FILE *);
int fileno(FILE *);
int rename(const char *,const char *);
int remove(const char *);
#define _IONBF 2
int setvbuf(FILE *,char *,int,size_t);
FILE *fdopen(int,const char *);
#endif
