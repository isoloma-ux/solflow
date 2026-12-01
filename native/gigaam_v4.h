#ifndef SOLFLOW_GIGAAM_V4_H
#define SOLFLOW_GIGAAM_V4_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void *sf_gigaam_v4_create(const char *encoder, const char *decoder,
                         const char *joiner, const char *tokens);
int32_t sf_gigaam_v4_accept(void *session, const float *pcm, int32_t count,
                           int32_t rate);
int32_t sf_gigaam_v4_finish(void *session);
char *sf_gigaam_v4_text(void *session);
const char *sf_gigaam_v4_json(void *session);
void sf_gigaam_v4_free_json(const char *json);
void sf_gigaam_v4_free_text(char *text);
void sf_gigaam_v4_destroy(void *session);

#ifdef __cplusplus
}
#endif
#endif
