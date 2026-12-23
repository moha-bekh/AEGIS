// SPDX-License-Identifier: MIT OR Apache-2.0
// Aegis — in-process timing of a real game (GAMING-03), loaded with LD_PRELOAD.
//
// AEGIS_FRAMELOG=FILE  every SDL_GL_SwapWindow() call (one presented frame) appends the
//                      CLOCK_MONOTONIC time in ns to FILE, one per line.
// AEGIS_TURNLOG=FILE   every printf whose text starts with "Turn " (0 A.D. prints one line per
//                      simulation turn, through __printf_chk) appends the same timestamp.
// Timestamps are taken inside the game's own thread, so a slow reader cannot skew them.
// Buffers are flushed every 64 entries: a run cut by SIGTERM loses at most 64 entries.
//
//   cc -O2 -shared -fPIC -o gameshim.so gameshim.c -ldl
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

struct tlog {
	const char *env;
	FILE *f;
	int init;
	unsigned long n;
};

static struct tlog frames = { .env = "AEGIS_FRAMELOG" }, turns = { .env = "AEGIS_TURNLOG" };

static void stamp(struct tlog *l)
{
	struct timespec ts;

	if (!l->init) {
		const char *p = getenv(l->env);

		l->init = 1;
		if (p && *p)
			l->f = fopen(p, "w");
	}
	if (!l->f)
		return;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	fprintf(l->f, "%lld\n", (long long)ts.tv_sec * 1000000000LL + ts.tv_nsec);
	if (++l->n % 64 == 0)
		fflush(l->f);
}

void SDL_GL_SwapWindow(void *window)
{
	static void (*real)(void *);

	if (!real)
		real = (void (*)(void *))dlsym(RTLD_NEXT, "SDL_GL_SwapWindow");
	real(window);
	stamp(&frames);
}

int __vprintf_chk(int flag, const char *fmt, va_list ap);

int __printf_chk(int flag, const char *fmt, ...)
{
	va_list ap;
	int r;

	va_start(ap, fmt);
	if (!strncmp(fmt, "Turn ", 5)) {
		stamp(&turns);
	} else if (!strcmp(fmt, "%s")) {
		va_list c;
		const char *s;

		va_copy(c, ap);
		s = va_arg(c, const char *);
		if (s && !strncmp(s, "Turn ", 5))
			stamp(&turns);
		va_end(c);
	}
	r = __vprintf_chk(flag, fmt, ap);
	va_end(ap);
	return r;
}

__attribute__((destructor)) static void close_logs(void)
{
	if (frames.f)
		fclose(frames.f);
	if (turns.f)
		fclose(turns.f);
}
