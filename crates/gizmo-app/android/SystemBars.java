// What `gizmo_app::android` runs on the activity's UI thread to show or hide the system bars.
//
// Hiding the status and navigation bars (a tablet's taskbar too) is a call on the window's views,
// and Android allows those only on the UI thread; the engine runs on its own. The one way to the UI
// thread is `Activity.runOnUiThread(Runnable)`, and a `Runnable` needs a class — this one, compiled
// to `system_bars.dex` by `scripts/android-dex.sh` and loaded from memory at run time.
package com.bdrtr.gizmo;

import android.app.Activity;
import android.os.Build;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;

public final class SystemBars implements Runnable {
    private final Activity activity;
    private final boolean visible;

    public SystemBars(Activity activity, boolean visible) {
        this.activity = activity;
        this.visible = visible;
    }

    @Override
    public void run() {
        Window window = activity.getWindow();
        if (window == null) {
            return;
        }
        cutout(window);
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(visible);
            WindowInsetsController controller = window.getInsetsController();
            if (controller == null) {
                return;
            }
            if (visible) {
                controller.show(WindowInsets.Type.systemBars());
            } else {
                // A swipe from the edge shows the bars for a moment, over the game, and they hide
                // again by themselves.
                controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                controller.hide(WindowInsets.Type.systemBars());
            }
        } else {
            int flags = View.SYSTEM_UI_FLAG_LAYOUT_STABLE;
            if (!visible) {
                flags |= View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY;
            }
            window.getDecorView().setSystemUiVisibility(flags);
        }
    }

    // With the bars hidden the window reaches into the screen's cutout (a camera hole) as well:
    // left to the default, Android kept a landscape game out of the cutout's edge, a black strip
    // the width of the status bar down one side (Redmi Note 10 Pro: 93 of 2400 pixels). With the
    // bars shown, the default again.
    private void cutout(Window window) {
        if (Build.VERSION.SDK_INT < 28) {
            return;
        }
        int mode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT;
        if (!visible) {
            mode = Build.VERSION.SDK_INT >= 30
                    ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                    : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }
        WindowManager.LayoutParams attrs = window.getAttributes();
        if (attrs.layoutInDisplayCutoutMode != mode) {
            attrs.layoutInDisplayCutoutMode = mode;
            window.setAttributes(attrs);
        }
    }
}
