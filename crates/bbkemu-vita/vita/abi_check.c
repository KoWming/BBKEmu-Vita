/* Keep the handwritten Rust FFI layouts in sync with the installed VitaSDK.
 * These same sizes/offsets are asserted by vita.rs's host tests. */
#include <stddef.h>
#include <psp2/ctrl.h>
#include <psp2/display.h>
#include <psp2/touch.h>
#include <psp2/gxm.h>
#include <psp2/audioout.h>
#include <psp2/appmgr.h>

_Static_assert(sizeof(SceCtrlData) == 32, "SceCtrlData size");
_Static_assert(offsetof(SceCtrlData, buttons) == 8, "SceCtrlData buttons");
_Static_assert(offsetof(SceCtrlData, lx) == 12, "SceCtrlData lx");
_Static_assert(offsetof(SceCtrlData, reserved) == 28, "SceCtrlData reserved");
_Static_assert(sizeof(SceTouchReport) == 16, "SceTouchReport size");
_Static_assert(offsetof(SceTouchReport, x) == 2, "SceTouchReport x");
_Static_assert(offsetof(SceTouchReport, info) == 14, "SceTouchReport info");
_Static_assert(sizeof(SceTouchData) == 144, "SceTouchData size");
_Static_assert(offsetof(SceTouchData, reportNum) == 12, "SceTouchData count");
_Static_assert(offsetof(SceTouchData, report) == 16, "SceTouchData reports");
_Static_assert(sizeof(SceDisplayFrameBuf) == 24, "SceDisplayFrameBuf size");
_Static_assert(offsetof(SceDisplayFrameBuf, base) == 4, "SceDisplayFrameBuf base");
_Static_assert(offsetof(SceDisplayFrameBuf, pitch) == 8, "SceDisplayFrameBuf pitch");
_Static_assert(sizeof(SceGxmTexture) == 16, "SceGxmTexture size");
_Static_assert(SCE_GXM_TEXTURE_FORMAT_U8U8U8_BGR == 0x98000000u, "BGR888 format");
_Static_assert(SCE_GXM_TEXTURE_FILTER_LINEAR == 1, "linear texture filter");
_Static_assert(SCE_AUDIO_OUT_MODE_MONO == 0, "PCM16 mono mode");
_Static_assert(SCE_AUDIO_OUT_MODE_STEREO == 1, "PCM16 stereo mode");
_Static_assert(SCE_CTRL_INTERCEPTED == 0x00010000u, "PS button / intercepted flag");
_Static_assert(sizeof(SceAppMgrAppState) == 128, "SceAppMgrAppState size");
_Static_assert(offsetof(SceAppMgrAppState, isSystemUiOverlaid) == 8, "isSystemUiOverlaid offset");
_Static_assert(sizeof(SceAppMgrSystemEvent) == 64, "SceAppMgrSystemEvent size");
