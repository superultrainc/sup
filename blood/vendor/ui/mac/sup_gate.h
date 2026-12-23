// SUP: counts the main layer's drawables in flight so a scene is only built when one is free.
#import <Foundation/Foundation.h>
#include <stdatomic.h>

@interface SupGate : NSObject {
@public
    _Atomic int inflight;       // committed and not yet presented (or dropped)
    _Atomic bool waiting;       // the event loop wants a wake when one is presented
    _Atomic uint64_t moved_ns;  // last commit or present, for the stuck-window fallback
    int limit;
    _Atomic uint64_t latest;    // the newest committed drawable's number
    _Atomic int retries;        // redraws asked for since a drawable last reached the screen
    _Atomic uint64_t host;      // shell handle, for those redraws
}
@end

struct UiMetal;
SupGate *ui_metal_sup_gate(struct UiMetal *m);
