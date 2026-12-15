/*
 * Minimal replacement for libjamesdsp's jdsp_header.h, holding only the
 * pieces the convolver copies use: the Convolver1D state, the fields of
 * JamesDSPLib the convolver touches, and the partition selection the
 * loader calls. Everything else in the upstream header (eq, crossfeed,
 * dynamics, liveprog) is not part of the convolver and is not carried.
 * The copied .c files below include this header under its original name.
 */
#ifndef MOCHY_JDSP_SHIM_H
#define MOCHY_JDSP_SHIM_H

#include <pthread.h>

#include "Effects/eel2/numericSys/FFTConvolver.h"
#include "generalDSP/TwoStageFFTConvolver.h"

#define MAX_BENCHMARK (10)

typedef struct
{
	float *impulseResponse;
	unsigned int impChannels, impulseLengthActual;
} tmpIRData;

typedef struct dspsys dspsys;
typedef struct dspsys JamesDSPLib;

typedef struct
{
	FFTConvolver2x2 *conv1d2x2_S_S;
	TwoStageFFTConvolver2x2 *conv1d2x2_T_S;
	FFTConvolver2x4x2 *conv1d2x4x2_S_S;
	TwoStageFFTConvolver2x4x2 *conv1d2x4x2_T_S;
	void (*process)(struct dspsys *, size_t);
} Convolver1D;

struct dspsys
{
	float trueSampleRate, fs;
	int convolverEnabled;
	Convolver1D conv;
	float *tmpBuffer[6];
	unsigned int blockSize;
	tmpIRData impulseResponseStorage;
	pthread_mutex_t lock;
};

void jdsp_lock(JamesDSPLib *jdsp);
void jdsp_unlock(JamesDSPLib *jdsp);
int selectConvPartitions(JamesDSPLib *jdsp, unsigned int impulseLengthActual, unsigned int *seg2Len);

void Convolver1DEnable(JamesDSPLib *jdsp);
void Convolver1DDisable(JamesDSPLib *jdsp);
void Convolver1DConstructor(JamesDSPLib *jdsp);
void Convolver1DDestructor(JamesDSPLib *jdsp);
int Convolver1DLoadImpulseResponse(JamesDSPLib *jdsp, float *tempImpulseFloat, unsigned int impChannels, size_t impulseLengthActual, char updateOld);

// host glue, ours: lifecycle and the per-call entry the convolver1D process pointers dispatch through
JamesDSPLib *mochy_jdsp_new(unsigned int blockSize, double fs);
void mochy_jdsp_free(JamesDSPLib *jdsp);
void mochy_jdsp_process(JamesDSPLib *jdsp, float *ioL, float *ioR, unsigned int n);

#endif
