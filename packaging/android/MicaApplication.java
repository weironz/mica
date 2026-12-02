package io.github.weironz.mica;

import android.app.Application;
import android.system.ErrnoException;
import android.system.Os;

/** Supply the sandbox path before NSH starts Mica's Rust UI on its own thread. */
public final class MicaApplication extends Application {
    @Override
    public void onCreate() {
        super.onCreate();
        try {
            Os.setenv("MICA_ANDROID_FILES_DIR", getFilesDir().getAbsolutePath(), true);
        } catch (ErrnoException error) {
            throw new IllegalStateException("Cannot initialize Mica's private storage", error);
        }
    }
}
