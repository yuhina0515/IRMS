package com.irms.app.nativeapp;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.os.Process;

/** Runs in its own process and starts the app again in a fresh one; see MainActivity.onDestroy. */
public class RestartActivity extends Activity {
    static final String OLD_PROCESS = "old_process";

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        // The old process ends by itself; make sure it is gone before the app starts.
        int old = getIntent().getIntExtra(OLD_PROCESS, 0);
        if (old != 0) Process.killProcess(old);
        startActivity(new Intent(this, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
        finish();
        Runtime.getRuntime().exit(0);
    }
}
