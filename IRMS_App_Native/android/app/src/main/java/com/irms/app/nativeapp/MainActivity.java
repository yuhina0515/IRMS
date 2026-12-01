package com.irms.app.nativeapp;

import android.Manifest;
import android.app.NativeActivity;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothManager;
import android.content.ActivityNotFoundException;
import android.content.ContentResolver;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.location.LocationManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Process;
import android.provider.OpenableColumns;
import android.provider.Settings;
import android.system.ErrnoException;
import android.system.Os;
import android.view.WindowManager;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

/** Host of the native (Rust + Slint) program: permissions and the few things only Java can do. */
public class MainActivity extends NativeActivity {
    static {
        // Runs JNI_OnLoad with the app's class loader current, which Bluetooth setup needs.
        // NativeActivity then opens the same library for android_main.
        System.loadLibrary("irms_android");
    }

    private static volatile WeakReference<MainActivity> current = new WeakReference<>(null);

    private static final int EXPORT_REQUEST = 2001;
    /** Written by the native code before it asks for a document (src/platform.rs). */
    private static final String EXPORT_FILE = "export-pending.csv";
    private static final int EXPORT_SAVED = 0;
    private static final int EXPORT_CANCELLED = 1;
    private static final int EXPORT_FAILED = 2;

    private static native void nativeExportDone(int status, String detail);

    /** Held from before the pending file is written until it has been copied or given up. */
    private static final AtomicBoolean exportBusy = new AtomicBoolean();

    /** Called from native code before it writes the pending file; false while one is in use. */
    public static boolean reserveExport() {
        return exportBusy.compareAndSet(false, true);
    }

    /** Called from native code when the export could not be started. */
    public static boolean releaseExport() {
        exportBusy.set(false);
        return true;
    }

    private static void finishExport(int status, String detail) {
        releaseExport();
        nativeExportDone(status, detail);
    }

    /** Called from native code: let the user pick where the pending CSV goes. */
    public static boolean exportCsv(String name) {
        MainActivity activity = current.get();
        if (activity == null) return false;
        activity.runOnUiThread(() -> activity.pickExportTarget(name));
        return true;
    }

    private void pickExportTarget(String name) {
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType("text/csv")
                .putExtra(Intent.EXTRA_TITLE, name);
        try {
            startActivityForResult(intent, EXPORT_REQUEST);
        } catch (ActivityNotFoundException | SecurityException e) {
            finishExport(EXPORT_FAILED, e.toString());
        }
    }

    /**
     * The CSV waits in a file rather than in memory, so this also works when Android rebuilt the app
     * while the picker was open. Copied off the UI thread: a document provider can be slow.
     */
    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request != EXPORT_REQUEST) {
            super.onActivityResult(request, result, data);
            return;
        }
        // Also after a process restart, where nothing reserved it.
        exportBusy.set(true);
        File source = new File(getFilesDir(), EXPORT_FILE);
        Uri target = result == RESULT_OK && data != null ? data.getData() : null;
        if (target == null) {
            source.delete();
            finishExport(EXPORT_CANCELLED, "");
            return;
        }
        ContentResolver resolver = getApplicationContext().getContentResolver();
        new Thread(() -> {
            // The source opens first: without it the target is left untouched.
            try (InputStream in = new FileInputStream(source);
                    OutputStream out = resolver.openOutputStream(target, "wt")) {
                if (out == null) throw new IOException("no output stream");
                byte[] buffer = new byte[64 * 1024];
                for (int n = in.read(buffer); n >= 0; n = in.read(buffer)) out.write(buffer, 0, n);
            } catch (IOException | RuntimeException e) {
                finishExport(EXPORT_FAILED, e.toString());
                return;
            }
            String name = displayName(resolver, target);
            source.delete();
            finishExport(EXPORT_SAVED, name);
        }).start();
    }

    private static String displayName(ContentResolver resolver, Uri target) {
        try (Cursor cursor = resolver.query(
                target, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) return cursor.getString(0);
        } catch (RuntimeException ignored) {
            // The file is written; only its name is unknown.
        }
        return "CSV 檔案";
    }

    /**
     * Called from native code before every scan or connect: 0 ready, 1 nearby-devices permission
     * missing (asks again), 2 Bluetooth off, 3 location permission missing (Android 11 and older,
     * asks again), 4 location services off (Android 11 and older: a scan would find nothing).
     */
    public static int bluetoothState() {
        MainActivity activity = current.get();
        boolean needsLocation = Build.VERSION.SDK_INT < Build.VERSION_CODES.S;
        if (activity == null) return needsLocation ? 3 : 1;
        if (!activity.missingBlePermissions().isEmpty()) {
            activity.runOnUiThread(activity::requestBlePermissions);
            return needsLocation ? 3 : 1;
        }
        BluetoothManager manager = activity.getSystemService(BluetoothManager.class);
        BluetoothAdapter adapter = manager == null ? null : manager.getAdapter();
        if (adapter == null || !adapter.isEnabled()) return 2;
        return needsLocation && !activity.locationEnabled() ? 4 : 0;
    }

    @SuppressWarnings("deprecation")
    private boolean locationEnabled() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            LocationManager location = getSystemService(LocationManager.class);
            return location != null && location.isLocationEnabled();
        }
        return Settings.Secure.getInt(getContentResolver(), Settings.Secure.LOCATION_MODE,
                Settings.Secure.LOCATION_MODE_OFF) != Settings.Secure.LOCATION_MODE_OFF;
    }

    /**
     * The native program can start only once per process and ends the process with its activity.
     * When Android rebuilds the activity (a configuration change the manifest cannot claim, such as
     * a system theme overlay), another process therefore starts the app again.
     */
    @Override
    protected void onDestroy() {
        if (isChangingConfigurations()) {
            startActivity(new Intent(this, RestartActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    .putExtra(RestartActivity.OLD_PROCESS, Process.myPid()));
        }
        super.onDestroy();
    }

    @Override
    protected void onCreate(Bundle state) {
        current = new WeakReference<>(this);
        passDeveloperArguments();
        super.onCreate(state);
        // The wearer watches the screen while exercising and does not touch it.
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        requestBlePermissions();
    }

    /** Back with nothing left to close: leave the app running (a session may be recording). */
    @Override
    public void finish() {
        moveTaskToBack(true);
    }

    /** Debug builds only: `adb shell am start ... --es irms_args "--simulate --view 2"`. */
    private void passDeveloperArguments() {
        if ((getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) == 0) return;
        String args = getIntent() == null ? null : getIntent().getStringExtra("irms_args");
        if (args == null) return;
        try {
            Os.setenv("IRMS_ARGS", args, true);
        } catch (ErrnoException ignored) {
            // The app then starts without the developer switches.
        }
    }

    private List<String> missingBlePermissions() {
        String[] wanted = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                ? new String[] {Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT}
                : new String[] {Manifest.permission.ACCESS_FINE_LOCATION};
        List<String> missing = new ArrayList<>();
        for (String permission : wanted) {
            if (checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) missing.add(permission);
        }
        return missing;
    }

    private void requestBlePermissions() {
        List<String> missing = missingBlePermissions();
        if (!missing.isEmpty()) requestPermissions(missing.toArray(new String[0]), 1001);
    }
}
