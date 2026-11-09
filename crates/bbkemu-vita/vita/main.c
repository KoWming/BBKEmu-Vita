// BBKEmu Vita - C entry shim.
//
// The Rust core (bbkemu-vita staticlib) owns all emulation, rendering and
// input logic; this shim only provides the Vita process entry point, the
// module lifecycle (sceAppMgr / module start-stop) and the main loop.
//
// Build: see Makefile in this directory (needs VitaSDK).

#include <psp2/kernel/processmgr.h>
#include <psp2/display.h>
#include <stdint.h>

int bbkemu_vita_start(void);
void bbkemu_vita_frame(void);
int bbkemu_vita_should_quit(void);
void bbkemu_vita_shutdown(void);

int main(void)
{
    if (bbkemu_vita_start() != 0) {
        sceKernelExitProcess(1);
        return 1;
    }

    while (!bbkemu_vita_should_quit()) {
        bbkemu_vita_frame();
    }

    bbkemu_vita_shutdown();
    sceKernelExitProcess(0);
    return 0;
}
