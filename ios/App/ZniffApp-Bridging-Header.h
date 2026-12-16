#ifndef ZNIFF_APP_BRIDGING_HEADER_H
#define ZNIFF_APP_BRIDGING_HEADER_H

#include <CoreGraphics/CGGeometry.h>
#include <stdbool.h>
#include <stdint.h>

typedef struct ZniffMobileApp ZniffMobileApp;
typedef struct ZniffMobileHostCall ZniffMobileHostCall;

typedef void (*ZniffMobileHostHandlerFn)(
    void *context,
    const char *json,
    ZniffMobileHostCall *call
);
typedef void (*ZniffMobileReleaseFn)(void *context);
typedef void (*ZniffMobileErrorFn)(void *context, const char *message);

ZniffMobileApp *zniff_mobile_create(CGRect frame);
void *zniff_mobile_view(ZniffMobileApp *app);
void zniff_mobile_destroy(ZniffMobileApp *app);
void zniff_mobile_start(ZniffMobileApp *app);
char *zniff_mobile_set_host_params(ZniffMobileApp *app, const char *json);
char *zniff_mobile_send_host_event(ZniffMobileApp *app, const char *name, const char *json);
void zniff_mobile_set_host_handler(
    ZniffMobileApp *app,
    const char *name,
    ZniffMobileHostHandlerFn handler,
    void *context,
    ZniffMobileReleaseFn release
);
void zniff_mobile_host_call_resolve(ZniffMobileHostCall *call, const char *json);
void zniff_mobile_host_call_reject(ZniffMobileHostCall *call, const char *message);
void zniff_mobile_set_error_handler(
    ZniffMobileApp *app,
    ZniffMobileErrorFn handler,
    void *context,
    ZniffMobileReleaseFn release
);
void zniff_mobile_string_free(char *s);

#endif
