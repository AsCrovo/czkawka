// CediniaFilePicker.java
// Launches the Android Storage Access Framework folder picker and calls back into
// Rust once the user makes a selection.
//
// For NativeActivity (no ComponentActivity): shows an AlertDialog with an EditText
// so the user can type/paste a path.  The SAF picker via startActivityForResult is
// also attempted if the manifest activity is CediniaActivity.

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.IntentSender;
import android.content.pm.PackageManager;
import android.media.MediaScannerConnection;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.PowerManager;
import android.provider.DocumentsContract;
import android.provider.MediaStore;
import android.provider.Settings;
import android.util.Log;
import android.view.View;
import android.widget.EditText;
import android.widget.LinearLayout;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.Set;

public class CediniaFilePicker {
    private static final String TAG = "CediniaFilePicker";

    // Request codes used with startActivityForResult (CediniaActivity path)
    static final int REQ_INCLUDE = 0x4345_0001;
    static final int REQ_EXCLUDE = 0x4345_0002;
    // Dedicated code for "pick a move destination folder".  Kept separate from
    // include/exclude so a move target can never be mistaken for a scan directory.
    static final int REQ_MOVE_TARGET = 0x4345_0003;

    // Field / record separators for the move result payload sent back to Rust.
    // Chosen so that paths (which may contain spaces, newlines, unicode) survive.
    private static final char SEP_FIELD = '\u0001';
    private static final char SEP_RECORD = '\u0002';

    // WakeLock held during scanning so Android does not throttle the process
    private static PowerManager.WakeLock sWakeLock = null;

    /**
     * Acquire a PARTIAL_WAKE_LOCK so the CPU keeps running while Czkawka
     * scans files in the background.  Safe to call from any thread.
     * A 60-minute safety timeout is set in case releaseWakeLock is never called.
     */
    public static void acquireWakeLock(Activity activity) {
        if (sWakeLock != null && sWakeLock.isHeld()) {
            Log.d(TAG, "acquireWakeLock: already held, skipping");
            return;
        }
        PowerManager pm = (PowerManager) activity.getSystemService(Activity.POWER_SERVICE);
        if (pm == null) {
            Log.e(TAG, "acquireWakeLock: PowerManager not available");
            return;
        }
        sWakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Cedinia:ScanWakeLock");
        sWakeLock.acquire(60 * 60 * 1000L /* 60 minutes timeout */);
        Log.i(TAG, "acquireWakeLock: acquired");
    }

    /**
     * Release the WakeLock acquired by {@link #acquireWakeLock}.
     * Silently ignored if no lock is currently held.
     */
    public static void releaseWakeLock(Activity activity) {
        if (sWakeLock != null && sWakeLock.isHeld()) {
            sWakeLock.release();
            sWakeLock = null;
            Log.i(TAG, "releaseWakeLock: released");
        } else {
            Log.d(TAG, "releaseWakeLock: not held, skipping");
        }
    }

    // permission helpers

    /**
     * Returns true if the app currently has broad file read access.
     * Android 11+: checks MANAGE_EXTERNAL_STORAGE.
     * Android 6-10: checks READ_EXTERNAL_STORAGE.
     * Below Android 6: always true.
     */
    public static boolean hasStoragePermission(Activity activity) {
        if (Build.VERSION.SDK_INT >= 30) {
            // Android 11+ - MANAGE_EXTERNAL_STORAGE
            return Environment.isExternalStorageManager();
        } else if (Build.VERSION.SDK_INT >= 23) {
            // Android 6-10 - runtime READ_EXTERNAL_STORAGE
            return activity.checkSelfPermission("android.permission.READ_EXTERNAL_STORAGE")
                    == PackageManager.PERMISSION_GRANTED;
        } else {
            return true;
        }
    }

    /**
     * Opens the appropriate system UI to grant storage permission:
     * - Android 11+: Settings > Special app access > All files access
     * - Android 6-10: requestPermissions for READ/WRITE_EXTERNAL_STORAGE
     */
    public static void requestStoragePermission(final Activity activity) {
        Log.i(TAG, "requestStoragePermission: API=" + Build.VERSION.SDK_INT);
        if (Build.VERSION.SDK_INT >= 30) {
            // Must send user to the special settings screen for MANAGE_EXTERNAL_STORAGE
            activity.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        Intent intent = new Intent(
                                Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                                Uri.parse("package:" + activity.getPackageName()));
                        activity.startActivity(intent);
                    } catch (Exception e) {
                        // Fallback: open the general "all files" settings page
                        Log.w(TAG, "requestStoragePermission: direct intent failed, opening generic: " + e);
                        try {
                            activity.startActivity(
                                    new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION));
                        } catch (Exception e2) {
                            Log.e(TAG, "requestStoragePermission: fallback also failed: " + e2);
                        }
                    }
                }
            });
        } else if (Build.VERSION.SDK_INT >= 23) {
            activity.requestPermissions(new String[]{
                    "android.permission.READ_EXTERNAL_STORAGE",
                    "android.permission.WRITE_EXTERNAL_STORAGE"
            }, 0x4345_0010);
        }
        // Below API 23: permissions are granted at install time, nothing to do
    }

    // nav bar visibility

    /**
     * Enables the "swipe from bottom edge to temporarily reveal the system nav bar"
     * (immersive-sticky) behaviour.  When the navigation bar is hidden by Slint's
     * renderer, a swipe from the bottom shows it transiently and it auto-hides again.
     *
     * API 30+: WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE.
     * API <30:  adds SYSTEM_UI_FLAG_IMMERSIVE_STICKY whenever HIDE_NAVIGATION is set.
     */
    public static void setupNavBar(final Activity activity) {
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (Build.VERSION.SDK_INT >= 30) {
                    android.view.WindowInsetsController controller =
                            activity.getWindow().getInsetsController();
                    if (controller != null) {
                        controller.setSystemBarsBehavior(
                            android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                        Log.i(TAG, "setupNavBar: BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE set (API 30+)");
                    } else {
                        Log.w(TAG, "setupNavBar: InsetsController is null");
                    }
                } else {
                    final View decorView = activity.getWindow().getDecorView();
                    decorView.setOnSystemUiVisibilityChangeListener(
                        new View.OnSystemUiVisibilityChangeListener() {
                            @Override
                            public void onSystemUiVisibilityChange(int visibility) {
                                if ((visibility & View.SYSTEM_UI_FLAG_HIDE_NAVIGATION) != 0
                                        && (visibility & View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY) == 0) {
                                    decorView.setSystemUiVisibility(
                                        visibility | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
                                }
                            }
                        }
                    );
                    int current = decorView.getSystemUiVisibility();
                    if ((current & View.SYSTEM_UI_FLAG_HIDE_NAVIGATION) != 0) {
                        decorView.setSystemUiVisibility(
                            current | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
                    }
                    Log.i(TAG, "setupNavBar: IMMERSIVE_STICKY listener configured (API < 30)");
                }
            }
        });
    }

    /**
     * Match the system bar icon colour to Cedinia's own theme. The app theme is
     * independent of the system dark/light setting, so dark icons must be requested
     * whenever the app is light - otherwise light icons stay invisible on a light
     * status bar (and vice-versa).
     */
    public static void applyThemeToSystemBars(final Activity activity, final boolean darkTheme) {
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                // Light bars (light theme) need dark icons; dark bars need light icons.
                final boolean darkIcons = !darkTheme;
                if (Build.VERSION.SDK_INT >= 30) {
                    android.view.WindowInsetsController controller =
                            activity.getWindow().getInsetsController();
                    if (controller != null) {
                        int mask = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                                 | android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                        controller.setSystemBarsAppearance(darkIcons ? mask : 0, mask);
                        Log.i(TAG, "applyThemeToSystemBars: darkIcons=" + darkIcons + " (API 30+)");
                    } else {
                        Log.w(TAG, "applyThemeToSystemBars: InsetsController is null");
                    }
                } else {
                    final View decorView = activity.getWindow().getDecorView();
                    int flags = decorView.getSystemUiVisibility();
                    int lightFlags = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
                    if (Build.VERSION.SDK_INT >= 26) {
                        lightFlags |= View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
                    }
                    if (darkIcons) {
                        flags |= lightFlags;
                    } else {
                        flags &= ~lightFlags;
                    }
                    decorView.setSystemUiVisibility(flags);
                    Log.i(TAG, "applyThemeToSystemBars: darkIcons=" + darkIcons + " (API < 30)");
                }
            }
        });
    }

    // called from Rust

    /** Open a URL in the system browser. */
    public static void openUrl(final Activity activity, final String url) {
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
                    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                    activity.startActivity(intent);
                } catch (Exception e) {
                    Log.e(TAG, "openUrl: failed to open " + url + ": " + e);
                }
            }
        });
    }

    // MIME type helper

    private static String getMimeType(String path) {
        int dot = path.lastIndexOf('.');
        if (dot < 0) return "*/*";
        switch (path.substring(dot + 1).toLowerCase()) {
            case "jpg": case "jpeg": return "image/jpeg";
            case "png":  return "image/png";
            case "gif":  return "image/gif";
            case "webp": return "image/webp";
            case "bmp":  return "image/bmp";
            case "heic": case "heif": return "image/heic";
            case "mp3":  return "audio/mpeg";
            case "flac": return "audio/flac";
            case "ogg":  return "audio/ogg";
            case "m4a":  return "audio/mp4";
            case "wav":  return "audio/wav";
            case "mp4":  return "video/mp4";
            case "mkv":  return "video/x-matroska";
            case "avi":  return "video/avi";
            case "mov":  return "video/quicktime";
            case "pdf":  return "application/pdf";
            case "zip":  return "application/zip";
            case "txt":  return "text/plain";
            default:     return "*/*";
        }
    }

    /**
     * Query MediaStore for a content:// URI matching the given filesystem path.
     * Returns null if the file is not indexed in MediaStore.
     *
     * The same file is addressable as /sdcard/..., /storage/emulated/0/... and
     * /storage/self/primary/..., while MediaStore stores only one of them in
     * MediaColumns.DATA, so every equivalent spelling is tried.
     */
    private static Uri queryMediaStoreUri(Activity activity, String path) {
        if (activity == null || path == null || path.isEmpty()) {
            return null;
        }
        ContentResolver cr = activity.getContentResolver();
        ArrayList<String> candidates = mediasStorePathCandidates(path);
        String[] projection = { android.provider.MediaStore.MediaColumns._ID };
        String   selection  = android.provider.MediaStore.MediaColumns.DATA + "=?";
        Uri[] collections = {
            MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
            MediaStore.Video.Media.EXTERNAL_CONTENT_URI,
            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
            MediaStore.Files.getContentUri("external"),
        };
        for (String candidate : candidates) {
            String[] args = { candidate };
            for (Uri col : collections) {
                try {
                    android.database.Cursor c = cr.query(col, projection, selection, args, null);
                    if (c != null) {
                        try {
                            if (c.moveToFirst()) {
                                long id = c.getLong(0);
                                return Uri.withAppendedPath(col, String.valueOf(id));
                            }
                        } finally {
                            c.close();
                        }
                    }
                } catch (Exception e) {
                    Log.d(TAG, "queryMediaStoreUri: " + col + " skipped: " + e);
                }
            }
        }
        Log.d(TAG, "queryMediaStoreUri: no row for " + path + " (tried " + candidates.size()
                + " spelling(s))");
        return null;
    }

    /** Every spelling of {@code path} that MediaStore may have in its _DATA column. */
    private static ArrayList<String> mediasStorePathCandidates(String path) {
        ArrayList<String> out = new ArrayList<String>();
        addIfAbsent(out, path);
        String canonical = canonicalPrimaryPath(path);
        addIfAbsent(out, canonical);
        String primary = "/storage/emulated/0";
        if (canonical.startsWith(primary)) {
            addIfAbsent(out, "/sdcard" + canonical.substring(primary.length()));
        }
        try {
            addIfAbsent(out, canonicalPrimaryPath(new File(path).getCanonicalPath()));
        } catch (Exception ignored) {
            // getCanonicalPath is best effort only.
        }
        return out;
    }

    private static void addIfAbsent(ArrayList<String> list, String value) {
        if (value != null && !value.isEmpty() && !list.contains(value)) {
            list.add(value);
        }
    }

    /**
     * Read back the _DATA column of a MediaStore row.
     * Used after ContentResolver.update() to learn the real destination path.
     */
    private static String queryPathForUri(ContentResolver cr, Uri uri) {
        if (cr == null || uri == null) {
            return null;
        }
        try {
            android.database.Cursor c = cr.query(uri,
                    new String[]{ MediaStore.MediaColumns.DATA }, null, null, null);
            if (c != null) {
                try {
                    if (c.moveToFirst() && !c.isNull(0)) {
                        return c.getString(0);
                    }
                } finally {
                    c.close();
                }
            }
        } catch (Exception e) {
            Log.d(TAG, "queryPathForUri: failed for " + uri + ": " + e);
        }
        return null;
    }

    /**
     * Open a file using the system default handler.
     * On API 26+ (minSdk) uses a MediaStore content:// URI so file:// exposure
     * exceptions are avoided.  Falls back to opening the parent folder when no
     * MediaStore entry exists for the file.
     */
    public static void openFile(final Activity activity, final String path) {
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    Uri contentUri = queryMediaStoreUri(activity, path);
                    if (contentUri == null) {
                        Log.w(TAG, "openFile: no MediaStore entry for " + path + " - opening folder");
                        String parent = new java.io.File(path).getParent();
                        if (parent != null) openFolderInternal(activity, parent);
                        return;
                    }
                    String mime = getMimeType(path);
                    Intent intent = new Intent(Intent.ACTION_VIEW);
                    intent.setDataAndType(contentUri, mime);
                    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                                  | Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    activity.startActivity(intent);
                    Log.i(TAG, "openFile: launched for " + path);
                } catch (Exception e) {
                    Log.e(TAG, "openFile: failed for " + path + ": " + e);
                }
            }
        });
    }

    private static void openFolderInternal(Activity activity, String path) {
        try {
            String docId;
            if (path.startsWith("/storage/emulated/0/")) {
                docId = "primary:" + path.substring("/storage/emulated/0/".length());
            } else if (path.equals("/storage/emulated/0")) {
                docId = "primary:";
            } else if (path.startsWith("/sdcard/")) {
                docId = "primary:" + path.substring("/sdcard/".length());
            } else if (path.equals("/sdcard")) {
                docId = "primary:";
            } else if (path.startsWith("/storage/")) {
                // Non-primary volume, e.g. /storage/FAEB-190A or /storage/FAEB-190A/Music.
                // DocumentsUI uses "<volumeId>:<subpath>" as the document ID.
                String rest = path.substring("/storage/".length());
                int slash = rest.indexOf('/');
                if (slash < 0) {
                    docId = rest + ":";
                } else {
                    docId = rest.substring(0, slash) + ":" + rest.substring(slash + 1);
                }
            } else {
                Log.w(TAG, "openFolder: unrecognised path prefix, cannot open: " + path);
                return;
            }
            // Build the DocumentsUI content URI via the official API so that the document ID
            // is correctly percent-encoded (e.g. slashes inside the ID become %2F).
            Uri folderUri = DocumentsContract.buildDocumentUri(
                    "com.android.externalstorage.documents", docId);
            Intent intent = new Intent(Intent.ACTION_VIEW);
            intent.setDataAndType(folderUri, DocumentsContract.Document.MIME_TYPE_DIR);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity.startActivity(intent);
            Log.i(TAG, "openFolder: launched for " + path + " (docId=" + docId + ")");
        } catch (Exception e) {
            Log.e(TAG, "openFolder: failed for " + path + ": " + e);
        }
    }

    /**
     * Open the folder at {@code path} in the system file manager.
     * Called from Rust via JNI.
     */
    public static void openFolder(final Activity activity, final String path) {
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                openFolderInternal(activity, path);
            }
        });
    }

    /** Launch the folder picker for an "include" directory (no initial path). */
    public static void pickIncludeDirectory(Activity activity) {
        Log.i(TAG, "pickIncludeDirectory called, API=" + Build.VERSION.SDK_INT
                + " activity=" + activity.getClass().getName());
        launchPicker(activity, true, "");
    }

    /** Launch the folder picker for an "include" directory starting at startPath. */
    public static void pickIncludeDirectory(Activity activity, String startPath) {
        Log.i(TAG, "pickIncludeDirectory called, API=" + Build.VERSION.SDK_INT
                + " startPath='" + startPath + "'");
        launchPicker(activity, true, startPath);
    }

    /** Launch the folder picker for an "exclude" directory (no initial path). */
    public static void pickExcludeDirectory(Activity activity) {
        Log.i(TAG, "pickExcludeDirectory called, API=" + Build.VERSION.SDK_INT
                + " activity=" + activity.getClass().getName());
        launchPicker(activity, false, "");
    }

    /** Launch the folder picker for an "exclude" directory starting at startPath. */
    public static void pickExcludeDirectory(Activity activity, String startPath) {
        Log.i(TAG, "pickExcludeDirectory called, API=" + Build.VERSION.SDK_INT
                + " startPath='" + startPath + "'");
        launchPicker(activity, false, startPath);
    }

    /** Launch the folder picker for a move destination (no initial path). */
    public static void pickMoveTargetDirectory(Activity activity) {
        Log.i(TAG, "pickMoveTargetDirectory called, API=" + Build.VERSION.SDK_INT
                + " activity=" + (activity == null ? "null" : activity.getClass().getName()));
        launchMoveTargetPicker(activity, "");
    }

    /** Launch the folder picker for a move destination starting at startPath. */
    public static void pickMoveTargetDirectory(Activity activity, String startPath) {
        Log.i(TAG, "pickMoveTargetDirectory called, API=" + Build.VERSION.SDK_INT
                + " startPath='" + startPath + "'");
        launchMoveTargetPicker(activity, startPath);
    }

    // internal

    private static void launchMoveTargetPicker(final Activity activity, final String startPath) {
        if (activity == null) {
            Log.e(TAG, "launchMoveTargetPicker: activity is null");
            onMoveTargetPicked("");
            return;
        }
        try {
            Log.i(TAG, "launchMoveTargetPicker: launching via CediniaPickerFragment, startPath='"
                    + startPath + "'");
            CediniaPickerFragment.launchForMoveTarget(activity, startPath);
        } catch (Exception e) {
            // Fallback: manual text entry, so the move sheet is never dead.
            Log.w(TAG, "launchMoveTargetPicker: Fragment approach failed (" + e
                    + "), falling back to dialog");
            showMoveTargetPathDialog(activity, startPath);
        }
    }

    /** Text-entry fallback for the move destination when SAF cannot be used. */
    static void showMoveTargetPathDialog(final Activity activity, final String startPath) {
        Log.i(TAG, "showMoveTargetPathDialog: startPath='" + startPath + "'");
        if (activity == null) {
            onMoveTargetPicked("");
            return;
        }
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                // Confirm, Cancel and the back key may all fire; only the first
                // one may reach Rust or the move sheet would report twice.
                final boolean[] delivered = new boolean[]{false};
                try {
                    final EditText et = new EditText(activity);
                    et.setHint("/storage/emulated/0/Pictures");
                    et.setSingleLine(true);
                    if (startPath != null && !startPath.trim().isEmpty()) {
                        et.setText(startPath.trim());
                    }

                    LinearLayout layout = new LinearLayout(activity);
                    layout.setOrientation(LinearLayout.VERTICAL);
                    int pad = (int)(16 * activity.getResources().getDisplayMetrics().density);
                    layout.setPadding(pad, pad, pad, pad);
                    layout.addView(et);

                    new AlertDialog.Builder(activity)
                        .setTitle("Move destination folder")
                        .setMessage("Enter a full path to a local folder:")
                        .setView(layout)
                        .setPositiveButton("OK", new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                if (delivered[0]) {
                                    return;
                                }
                                delivered[0] = true;
                                String path = et.getText().toString().trim();
                                Log.i(TAG, "showMoveTargetPathDialog confirmed: path='" + path + "'");
                                if (!path.isEmpty()) {
                                    onMoveTargetPicked(canonicalPrimaryPath(path));
                                } else {
                                    onMoveTargetPicked("");
                                }
                            }
                        })
                        .setNegativeButton("Cancel", new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                if (delivered[0]) {
                                    return;
                                }
                                delivered[0] = true;
                                Log.i(TAG, "showMoveTargetPathDialog: user cancelled");
                                onMoveTargetPicked("");
                            }
                        })
                        .setOnCancelListener(new DialogInterface.OnCancelListener() {
                            @Override
                            public void onCancel(DialogInterface dialog) {
                                if (delivered[0]) {
                                    return;
                                }
                                delivered[0] = true;
                                Log.i(TAG, "showMoveTargetPathDialog: dismissed by back key");
                                onMoveTargetPicked("");
                            }
                        })
                        .show();
                } catch (Exception e) {
                    Log.e(TAG, "showMoveTargetPathDialog: failed: " + e);
                    if (!delivered[0]) {
                        delivered[0] = true;
                        onMoveTargetPicked("");
                    }
                }
            }
        });
    }

    private static void launchPicker(final Activity activity, final boolean isInclude,
                                     final String startPath) {
        // Use a headless Fragment so that startActivityForResult / onActivityResult
        // works correctly with a plain NativeActivity (no subclass required).
        try {
            Log.i(TAG, "launchPicker: launching via CediniaPickerFragment"
                    + " isInclude=" + isInclude + " startPath='" + startPath + "'");
            CediniaPickerFragment.launch(activity, isInclude, startPath);
        } catch (Exception e) {
            // Fallback: if the Fragment approach fails for any reason, offer a
            // text-entry dialog so the user can still type a path manually.
            Log.w(TAG, "launchPicker: Fragment approach failed (" + e + "), falling back to dialog");
            showPathDialog(activity, isInclude);
        }
    }

    /** Text-entry fallback for NativeActivity where SAF result cannot be received. */
    static void showPathDialog(final Activity activity, final boolean isInclude) {
        Log.i(TAG, "showPathDialog: isInclude=" + isInclude);
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                final EditText et = new EditText(activity);
                et.setHint(isInclude ? "/sdcard/DCIM" : "/sdcard/Android");
                et.setSingleLine(true);

                LinearLayout layout = new LinearLayout(activity);
                layout.setOrientation(LinearLayout.VERTICAL);
                int pad = (int)(16 * activity.getResources().getDisplayMetrics().density);
                layout.setPadding(pad, pad, pad, pad);
                layout.addView(et);

                new AlertDialog.Builder(activity)
                    .setTitle(isInclude ? "Add scan directory" : "Add exclude directory")
                    .setMessage("Enter a full path (e.g. /sdcard/DCIM):")
                    .setView(layout)
                    .setPositiveButton("Add", new DialogInterface.OnClickListener() {
                        @Override
                        public void onClick(DialogInterface dialog, int which) {
                            String path = et.getText().toString().trim();
                            Log.i(TAG, "showPathDialog confirmed: path='" + path
                                    + "' isInclude=" + isInclude);
                            if (!path.isEmpty()) {
                                onDirectoryPicked(path, isInclude);
                            } else {
                                Log.w(TAG, "showPathDialog: empty path, ignoring");
                            }
                        }
                    })
                    .setNegativeButton("Cancel", new DialogInterface.OnClickListener() {
                        @Override
                        public void onClick(DialogInterface dialog, int which) {
                            Log.i(TAG, "showPathDialog: user cancelled");
                        }
                    })
                    .show();
            }
        });
    }

    /**
     * Called by CediniaActivity.onActivityResult (SAF path).
     */
    public static void handleActivityResult(
            Activity activity,
            int requestCode,
            int resultCode,
            Intent data) {

        Log.i(TAG, "handleActivityResult: requestCode=0x" + Integer.toHexString(requestCode)
                + " resultCode=" + resultCode + " data=" + data);

        if (requestCode == REQ_MOVE_TARGET) {
            if (resultCode == Activity.RESULT_OK && data != null) {
                Uri treeUri = data.getData();
                if (treeUri == null) {
                    Log.w(TAG, "handleActivityResult: move target tree URI is null");
                    onMoveTargetPicked("");
                } else {
                    persistPermission(activity, treeUri);
                    String path = canonicalPrimaryPath(resolveTreeUriToPath(treeUri));
                    Log.i(TAG, "handleActivityResult: move target path='" + path + "'");
                    onMoveTargetPicked(path);
                }
            } else {
                Log.i(TAG, "handleActivityResult: move target picker cancelled");
                onMoveTargetPicked("");
            }
            return;
        }

        if (requestCode != REQ_INCLUDE && requestCode != REQ_EXCLUDE) {
            Log.d(TAG, "handleActivityResult: not our request, ignoring");
            return;
        }
        if (resultCode != Activity.RESULT_OK || data == null) {
            Log.i(TAG, "handleActivityResult: cancelled or null data - resultCode=" + resultCode);
            return;
        }

        Uri treeUri = data.getData();
        if (treeUri == null) {
            Log.w(TAG, "handleActivityResult: null tree URI");
            return;
        }

        persistPermission(activity, treeUri);
        String path = resolveTreeUriToPath(treeUri);
        boolean isInclude = (requestCode == REQ_INCLUDE);
        Log.i(TAG, "handleActivityResult: resolved path='" + path + "' isInclude=" + isInclude);
        onDirectoryPicked(path, isInclude);
    }

    static void persistPermission(Activity activity, Uri treeUri) {
        try {
            int flags = Intent.FLAG_GRANT_READ_URI_PERMISSION;
            activity.getContentResolver().takePersistableUriPermission(treeUri, flags);
            Log.d(TAG, "persistPermission: ok for " + treeUri);
        } catch (SecurityException e) {
            Log.d(TAG, "persistPermission: provider does not support persistable perms - " + e.getMessage());
        }
    }

    /**
     * Map every flavour of the main shared storage prefix to the canonical
     * /storage/emulated/0 form that MediaStore stores in its _DATA column.
     *
     * Without this the picker returns /sdcard/... while MediaStore has
     * /storage/emulated/0/..., so the row lookup misses and the move silently
     * falls back to the plain file API (which is what makes MIUI cloud sync
     * re-upload the file as a second copy).
     *
     * Non-path values (e.g. content:// URIs from third-party providers) are
     * returned untouched so the Rust side can report a clear error instead of
     * operating on a mangled string.
     */
    static String canonicalPrimaryPath(String path) {
        if (path == null) {
            return "";
        }
        String p = path.trim().replace('\\', '/');
        if (!p.startsWith("/")) {
            return p;
        }
        while (p.length() > 1 && p.endsWith("/")) {
            p = p.substring(0, p.length() - 1);
        }
        // Only whole prefixes - never "/sdcard2" or "/storage/self/primaryfoo".
        if (p.equals("/sdcard") || p.startsWith("/sdcard/")) {
            p = "/storage/emulated/0" + p.substring("/sdcard".length());
        } else if (p.equals("/storage/self/primary") || p.startsWith("/storage/self/primary/")) {
            p = "/storage/emulated/0" + p.substring("/storage/self/primary".length());
        }
        return p;
    }

    /**
     * Best-effort conversion of a SAF tree URI to a filesystem path.
     */
    static String resolveTreeUriToPath(Uri treeUri) {
        Log.d(TAG, "resolveTreeUriToPath: input=" + treeUri);
        try {
            String docId = DocumentsContract.getTreeDocumentId(treeUri);
            Log.d(TAG, "resolveTreeUriToPath: treeDocId=" + docId);

            if (docId == null) {
                return treeUri.toString();
            }

            // Some providers expose a real filesystem path through "raw:".
            if (docId.startsWith("raw:")) {
                String raw = docId.substring("raw:".length());
                Log.i(TAG, "resolveTreeUriToPath: raw docId -> " + raw);
                return canonicalPrimaryPath(raw);
            }

            String authority = (treeUri.getAuthority() == null) ? "" : treeUri.getAuthority();
            if ("com.android.providers.downloads.documents".equals(authority)
                    && ("downloads".equals(docId) || "msd:downloads".equals(docId))) {
                return "/storage/emulated/0/Download";
            }

            int colon = docId.indexOf(':');
            if (colon < 0) {
                return treeUri.toString();
            }

            String volume = docId.substring(0, colon);
            String subPath = docId.substring(colon + 1);
            String root;
            if ("primary".equalsIgnoreCase(volume)) {
                root = "/storage/emulated/0";
            } else if ("home".equalsIgnoreCase(volume)) {
                // DocumentsUI's "home:" tree is the Documents folder on recent
                // Android releases.
                root = "/storage/emulated/0/Documents";
            } else {
                root = "/storage/" + volume;
            }

            String result = subPath.isEmpty() ? root : root + "/" + subPath;
            // Unify the include/exclude results with MediaStore's _DATA format too.
            result = canonicalPrimaryPath(result);
            Log.i(TAG, "resolveTreeUriToPath: result=" + result);
            return result;
        } catch (Exception e) {
            Log.w(TAG, "resolveTreeUriToPath: exception, returning raw URI string: " + e);
            return treeUri.toString();
        }
    }

    // ------------------------------------------------------------------
    // Move to folder (Similar Images "move" feature, plan 3)
    //
    // Primary path  : MediaStore ContentResolver.update(RELATIVE_PATH, DISPLAY_NAME).
    //                 This is an atomic re-index, not a delete+create, so cloud-sync
    //                 providers (e.g. Xiaomi Gallery) do not see the file vanish and
    //                 re-upload a second copy from the cloud.
    // Fallback path : hardened java.io move - renameTo, else stream-copy with a
    //                 byte-length check before the source is deleted.
    // ------------------------------------------------------------------

    /** One file scheduled for a move. */
    private static final class MoveItem {
        String srcPath;
        String srcName;
        String srcParent;
        String targetDir;
        String relPath;        // MediaStore RELATIVE_PATH, e.g. "Pictures/Sorted/"
        String destPath;       // filled in once the move actually happened
        boolean hasMediaUri;   // a MediaStore row was found for this source
    }

    /** Aggregated outcome of one batch. */
    private static final class MoveStats {
        int moved;
        int failed;
        int skippedSameDir;
        int fallbackMoved;
        boolean cancelled;
        final ArrayList<String> movedSources = new ArrayList<String>();
        final ArrayList<String> errors = new ArrayList<String>();
    }

    /** An in-flight batch, possibly paused while the write-consent dialog is shown. */
    private static final class PendingBatch {
        Activity activity;
        boolean useMediaStore;
        final ArrayList<MoveItem> items = new ArrayList<MoveItem>();
        final ArrayList<Uri> uris = new ArrayList<Uri>();   // parallel to items-with-uri
        final ArrayList<MoveItem> uriItems = new ArrayList<MoveItem>();
        final ArrayList<MoveItem> fileQueue = new ArrayList<MoveItem>();
        final MoveStats stats = new MoveStats();
    }

    private static final Object MOVE_LOCK = new Object();
    /** Only one move batch may be waiting for the consent dialog at a time. */
    private static volatile PendingBatch sPending = null;

    /**
     * Move {@code joinedPaths} (separated by '\u0001') into {@code targetDirAbs}.
     * Returns immediately; the outcome arrives through
     * {@link #onMoveFinished(String)} on the Rust side.
     */
    public static void moveToFolder(final Activity activity, final String joinedPaths,
                                    final String targetDirAbs, final boolean useMediaStore) {
        if (activity == null) {
            Log.e(TAG, "moveToFolder: activity is null");
            return;
        }
        final ArrayList<String> paths = new ArrayList<String>();
        if (joinedPaths != null && !joinedPaths.isEmpty()) {
            for (String p : joinedPaths.split("\u0001")) {
                if (p != null && !p.isEmpty()) {
                    paths.add(p);
                }
            }
        }
        Log.i(TAG, "moveToFolder: count=" + paths.size() + " target='" + targetDirAbs
                + "' useMediaStore=" + useMediaStore);

        final PendingBatch batch = new PendingBatch();
        batch.activity = activity;
        batch.useMediaStore = useMediaStore;
        synchronized (MOVE_LOCK) {
            if (sPending != null) {
                Log.w(TAG, "moveToFolder: rejecting concurrent batch while previous batch is active");
                batch.stats.failed = Math.max(1, paths.size());
                batch.stats.errors.add("another move operation is already in progress");
                finishBatch(batch);
                return;
            }
            sPending = batch;
        }

        // Unify /sdcard and /storage/self/primary with the /storage/emulated/0
        // spelling MediaStore uses, so same-directory checks and RELATIVE_PATH
        // computation cannot disagree with the indexed path.
        final String targetDir = canonicalPrimaryPath(normalizeDirPath(targetDirAbs));
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    prepareBatch(batch, paths, targetDir);
                    applyMediaStoreBatch(batch);
                } catch (Throwable t) {
                    Log.e(TAG, "moveToFolder: prepare failed: " + t);
                    batch.stats.errors.add("prepare: " + t);
                    batch.stats.failed += Math.max(1, batch.items.size());
                    finishBatch(batch);
                }
            }
        }, "cedinia-move-prepare").start();
    }

    /** Validate every source, compute RELATIVE_PATH and split the work into two queues. */
    private static void prepareBatch(PendingBatch batch, ArrayList<String> paths, String targetDirRaw) {
        final String targetDir = canonicalPrimaryPath(targetDirRaw);
        for (String raw : paths) {
            MoveItem it = new MoveItem();
            // Keep the raw source untouched: the moved-paths report is matched
            // verbatim against the Rust SESSION/UI model.
            it.srcPath = raw;
            File srcFile = new File(raw);
            it.srcName = srcFile.getName();
            String parent = srcFile.getParent();
            it.srcParent = (parent == null) ? "" : canonicalPrimaryPath(normalizeDirPath(parent));
            it.targetDir = targetDir;

            if (targetDir.isEmpty() || !targetDir.startsWith("/")) {
                batch.stats.failed++;
                batch.stats.errors.add(raw + "\n  invalid target directory: '" + targetDir + "'");
                continue;
            }
            if (it.srcParent.equals(targetDir)) {
                // Never treat a same-directory move as a rename/overwrite or error.
                batch.stats.skippedSameDir++;
                continue;
            }
            if (!isSameVolume(raw, targetDir)) {
                batch.items.add(it);
                batch.fileQueue.add(it);
                continue;
            }
            it.relPath = relativePathFor(targetDir);
            // Only public media trees accept a MediaStore RELATIVE_PATH update;
            // asking for consent elsewhere just shows a write dialog that is
            // then refused, so go straight to the file layer instead.
            if (batch.useMediaStore && it.relPath != null && isAllowedTargetDir(targetDir)) {
                Uri uri = queryMediaStoreUri(batch.activity, raw);
                if (uri != null) {
                    it.hasMediaUri = true;
                    batch.items.add(it);
                    batch.uris.add(uri);
                    batch.uriItems.add(it);
                    continue;
                }
                Log.d(TAG, "prepareBatch: no MediaStore row, file layer: " + raw);
            }
            batch.items.add(it);
            batch.fileQueue.add(it);
        }
        Log.i(TAG, "prepareBatch: mediaCandidates=" + batch.uris.size()
                + " fileLayer=" + batch.fileQueue.size()
                + " sameDirSkipped=" + batch.stats.skippedSameDir
                + " rejected=" + batch.stats.failed);
    }

    /**
     * Relocate one MediaStore row in place, avoiding destination name clashes.
     *
     * A successful update() already moved the file inside MediaStore's index, so
     * no media scan may follow - scanning the old path again makes MIUI/cloud
     * sync treat the move as a deletion plus a new upload.
     *
     * @return true when the row was updated. A SecurityException is rethrown so
     *         the caller can escalate to the single write-consent dialog.
     */
    private static boolean tryUpdateMediaStoreItem(PendingBatch batch, ContentResolver cr,
                                                   Uri uri, MoveItem it) {
        File dest = uniqueDestFile(new File(it.targetDir), it.srcName);
        if (dest == null) {
            Log.w(TAG, "mediaStore move: too many name collisions in " + it.targetDir);
            return false;
        }
        String desiredName = dest.getName();
        ContentValues cv = new ContentValues();
        cv.put(MediaStore.MediaColumns.RELATIVE_PATH, it.relPath);
        cv.put(MediaStore.MediaColumns.DISPLAY_NAME, desiredName);
        int rows = cr.update(uri, cv, null, null);
        if (rows <= 0) {
            Log.w(TAG, "mediaStore update affected 0 rows: " + it.srcPath);
            return false;
        }
        String actual = queryPathForUri(cr, uri);
        if (actual == null || actual.isEmpty()) {
            actual = it.targetDir + "/" + desiredName;
        } else {
            actual = canonicalPrimaryPath(actual);
        }
        it.destPath = actual;
        batch.stats.moved++;
        batch.stats.movedSources.add(it.srcPath);
        Log.i(TAG, "mediaStore move ok: " + it.srcPath + " -> " + it.destPath);
        return true;
    }

    /**
     * Try to relocate every MediaStore-backed item with ContentResolver.update().
     * The first SecurityException escalates the whole remaining batch to a single
     * MediaStore.createWriteRequest() consent dialog.
     */
    private static void applyMediaStoreBatch(final PendingBatch batch) {
        if (batch.uris.isEmpty()) {
            runFileLayer(batch);
            return;
        }
        new Thread(new Runnable() {
            @Override
            public void run() {
                final ContentResolver cr = batch.activity.getContentResolver();
                IntentSender fallbackSender = null;
                boolean needsConsent = false;

                for (int i = 0; i < batch.uris.size(); i++) {
                    MoveItem it = batch.uriItems.get(i);
                    Uri uri = batch.uris.get(i);
                    try {
                        if (!tryUpdateMediaStoreItem(batch, cr, uri, it)) {
                            batch.fileQueue.add(it);
                        }
                    } catch (SecurityException se) {
                        // Covers RecoverableSecurityException on API 29.
                        Log.i(TAG, "mediaStore update needs consent: " + se.getClass().getName());
                        needsConsent = true;
                        if (Build.VERSION.SDK_INT == 29
                                && se instanceof android.app.RecoverableSecurityException) {
                            fallbackSender = ((android.app.RecoverableSecurityException) se)
                                    .getUserAction().getActionIntent().getIntentSender();
                        }
                        break;
                    } catch (IllegalArgumentException | UnsupportedOperationException ue) {
                        Log.w(TAG, "mediaStore update unsupported for " + it.srcPath + ": " + ue);
                        batch.fileQueue.add(it);
                    } catch (Exception e) {
                        Log.w(TAG, "mediaStore update failed for " + it.srcPath + ": " + e);
                        batch.fileQueue.add(it);
                    }
                }

                if (!needsConsent) {
                    batch.uris.clear();
                    batch.uriItems.clear();
                    runFileLayer(batch);
                    return;
                }

                // One dialog for everything still pending in the MediaStore lane.
                // Items that merely failed with 0 rows are retried through MediaStore
                // first, so they must leave the file-layer queue to avoid moving twice.
                ArrayList<Uri> remainingUris = new ArrayList<Uri>();
                ArrayList<MoveItem> remainingItems = new ArrayList<MoveItem>();
                for (int i = 0; i < batch.uris.size(); i++) {
                    MoveItem it = batch.uriItems.get(i);
                    if (it.destPath != null) {
                        continue;
                    }
                    remainingUris.add(batch.uris.get(i));
                    remainingItems.add(it);
                    batch.fileQueue.remove(it);
                }
                batch.uris.clear();
                batch.uris.addAll(remainingUris);
                batch.uriItems.clear();
                batch.uriItems.addAll(remainingItems);

                Log.i(TAG, "applyMediaStoreBatch: asking consent for "
                        + remainingUris.size() + " uri(s)");
                CediniaWriteRequestFragment.launch(batch.activity, remainingUris, fallbackSender);
            }
        }, "cedinia-move-mediastore").start();
    }

    /**
     * Called by CediniaWriteRequestFragment once the system consent dialog closes.
     * RESULT_OK -> apply the batch with ContentResolver.update on a worker thread.
     * Anything else -> the user declined: abort, never silently fall back to file moves.
     */
    public static void handleWriteRequestResult(Activity activity, int requestCode,
                                                int resultCode, Intent data) {
        if (requestCode != CediniaWriteRequestFragment.REQ_WRITE_REQUEST) {
            return;
        }
        final PendingBatch batch;
        synchronized (MOVE_LOCK) {
            batch = sPending;
        }
        if (batch == null) {
            Log.w(TAG, "handleWriteRequestResult: no pending batch");
            return;
        }
        if (resultCode != Activity.RESULT_OK || activity == null) {
            Log.i(TAG, "handleWriteRequestResult: declined or detached - aborting");
            batch.stats.cancelled = true;
            batch.stats.failed += batch.uris.size();
            batch.uris.clear();
            batch.uriItems.clear();
            batch.fileQueue.clear();
            finishBatch(batch);
            return;
        }

        Log.i(TAG, "handleWriteRequestResult: granted for " + batch.uris.size() + " uri(s)");
        new Thread(new Runnable() {
            @Override
            public void run() {
                ContentResolver cr = batch.activity.getContentResolver();
                for (int i = 0; i < batch.uris.size(); i++) {
                    Uri uri = batch.uris.get(i);
                    MoveItem it = batch.uriItems.get(i);
                    if (it.destPath != null) {
                        continue;
                    }
                    try {
                        if (!tryUpdateMediaStoreItem(batch, cr, uri, it)) {
                            batch.fileQueue.add(it);
                        }
                    } catch (IllegalArgumentException | UnsupportedOperationException ue) {
                        Log.w(TAG, "post-consent update unsupported: " + it.srcPath + " - " + ue);
                        batch.fileQueue.add(it);
                    } catch (Exception e) {
                        Log.w(TAG, "post-consent update failed: " + it.srcPath + " - " + e);
                        batch.fileQueue.add(it);
                    }
                }
                batch.uris.clear();
                batch.uriItems.clear();
                runFileLayer(batch);
            }
        }, "cedinia-move-post-consent").start();
    }

    /** Hardened java.io fallback for anything MediaStore could not relocate. */
    private static void runFileLayer(PendingBatch batch) {
        for (MoveItem it : batch.fileQueue) {
            if (it.destPath != null) {
                continue;
            }
            String err = moveFileHardened(batch.activity, it.srcPath, it.targetDir);
            if (err == null) {
                batch.stats.moved++;
                if (batch.useMediaStore) {
                    batch.stats.fallbackMoved++;
                }
                batch.stats.movedSources.add(it.srcPath);
            } else {
                batch.stats.failed++;
                batch.stats.errors.add(it.srcPath + "\n  " + err);
            }
        }
        batch.fileQueue.clear();
        finishBatch(batch);
    }

    /**
     * Move a single file with the plain file API.
     * renameTo -> stream copy preserving lastModified -> verify byte length -> delete source.
     * Returns null on success, or an error message.
     */
    private static String moveFileHardened(Activity activity, String srcPath, String targetDir) {
        File src = new File(srcPath);
        if (!src.exists()) {
            return "source does not exist";
        }
        if (!src.isFile()) {
            return "source is not a regular file";
        }
        File dir = new File(targetDir);
        if (!dir.isDirectory() && !dir.mkdirs()) {
            return "cannot create target directory: " + targetDir;
        }

        File dest = uniqueDestFile(dir, src.getName());
        if (dest == null) {
            return "too many name collisions in " + targetDir;
        }

        if (src.renameTo(dest)) {
            scanPaths(activity, srcPath, dest.getAbsolutePath());
            return null;
        }

        long srcLen = src.length();
        long srcMod = src.lastModified();
        InputStream in = null;
        OutputStream out = null;
        try {
            in = new FileInputStream(src);
            out = new FileOutputStream(dest);
            byte[] buf = new byte[64 * 1024];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
            out.flush();
            ((FileOutputStream) out).getFD().sync();
        } catch (Exception e) {
            closeQuietly(in);
            closeQuietly(out);
            // Never leave a truncated image behind.
            if (!dest.delete()) {
                Log.w(TAG, "moveFileHardened: could not remove partial file " + dest);
            }
            return "copy failed: " + e;
        } finally {
            closeQuietly(in);
            closeQuietly(out);
        }

        long destLen = dest.length();
        if (destLen != srcLen) {
            if (!dest.delete()) {
                Log.w(TAG, "moveFileHardened: could not remove size-mismatched file " + dest);
            }
            return "size mismatch after copy (" + destLen + " != " + srcLen + ")";
        }
        if (srcMod > 0 && !dest.setLastModified(srcMod)) {
            Log.d(TAG, "moveFileHardened: could not preserve lastModified for " + dest);
        }
        if (!src.delete()) {
            return "copied but could not remove the source (a duplicate was left in place)";
        }
        scanPaths(activity, srcPath, dest.getAbsolutePath());
        return null;
    }

    private static void closeQuietly(java.io.Closeable c) {
        if (c != null) {
            try {
                c.close();
            } catch (Exception ignored) {
                // nothing useful to do
            }
        }
    }

    /** Find a free name in {@code dir}, incrementing "name (N).ext" up to 999. */
    private static File uniqueDestFile(File dir, String name) {
        File direct = new File(dir, name);
        if (!direct.exists()) {
            return direct;
        }
        String stem = name;
        String ext = "";
        int dot = name.lastIndexOf('.');
        if (dot > 0) {
            stem = name.substring(0, dot);
            ext = name.substring(dot);
        }
        for (int i = 1; i <= 999; i++) {
            File cand = new File(dir, stem + " (" + i + ")" + ext);
            if (!cand.exists()) {
                return cand;
            }
        }
        return null;
    }

    /**
     * Tell the media scanner about the file that moved (old and new path).
     * Deliberately scans by PATH only - never ContentResolver.delete() by _ID, because
     * on Android 11+ FUSE the old row may already point at the new file and deleting
     * it would destroy the image that was just moved.
     */
    private static void scanPaths(Activity activity, String oldPath, String newPath) {
        if (activity == null) {
            return;
        }
        try {
            MediaScannerConnection.scanFile(activity.getApplicationContext(),
                    new String[]{oldPath, newPath}, null, null);
        } catch (Exception e) {
            Log.d(TAG, "scanPaths: skipped: " + e);
        }
    }

    /**
     * Encode the batch outcome for the Rust side.
     * Header: moved \u0001 failed \u0001 skippedSameDir \u0001 cancelled
     * Then one record per moved source path, then one record per error.
     * The moved list is preceded by a separator count so both sides can split
     * unambiguously without guessing.
     */
    private static void finishBatch(PendingBatch batch) {
        synchronized (MOVE_LOCK) {
            if (sPending == batch) {
                sPending = null;
            }
        }
        StringBuilder sb = new StringBuilder();
        sb.append(batch.stats.moved).append(SEP_FIELD)
          .append(batch.stats.failed).append(SEP_FIELD)
          .append(batch.stats.skippedSameDir).append(SEP_FIELD)
          .append(batch.stats.cancelled ? 1 : 0).append(SEP_FIELD)
          .append(batch.stats.movedSources.size()).append(SEP_FIELD)
          .append(batch.stats.fallbackMoved);
        for (String ok : batch.stats.movedSources) {
            sb.append(SEP_RECORD).append(ok);
        }
        for (String err : batch.stats.errors) {
            sb.append(SEP_RECORD).append(err);
        }
        String payload = sb.toString();
        Log.i(TAG, "finishBatch: moved=" + batch.stats.moved + " failed=" + batch.stats.failed
                + " skipped=" + batch.stats.skippedSameDir + " cancelled=" + batch.stats.cancelled);
        onMoveFinished(payload);
    }

    /** Normalise a directory path: forward slashes, no trailing slash. */
    static String normalizeDirPath(String path) {
        if (path == null) {
            return "";
        }
        String p = path.trim().replace('\\', '/');
        while (p.length() > 1 && p.endsWith("/")) {
            p = p.substring(0, p.length() - 1);
        }
        return p;
    }

    /** Strip the primary-storage prefix; the remainder is a MediaStore RELATIVE_PATH. */
    static String stripPrimaryStorage(String absPath) {
        String p = normalizeDirPath(absPath);
        String[] prefixes = {"/storage/emulated/0", "/sdcard", "/storage/self/primary"};
        for (String pre : prefixes) {
            if (p.equals(pre)) {
                return "";
            }
            if (p.startsWith(pre + "/")) {
                return p.substring(pre.length() + 1);
            }
        }
        return null;
    }

    /** MediaStore RELATIVE_PATH (always trailing '/'), or null when not eligible. */
    static String relativePathFor(String absPath) {
        String rel = stripPrimaryStorage(absPath);
        if (rel == null || rel.isEmpty()) {
            return null;
        }
        return rel + "/";
    }

    /**
     * Top-level public directories MediaStore may relocate into.
     * Images live in DCIM/ and Pictures/; videos additionally in Movies/.
     * Download/ and Documents/ are accepted because MediaStore indexes them too.
     */
    private static final String[] ALLOWED_MEDIA_DIRS = {
        "DCIM", "Pictures", "Movies", "Music", "Download", "Documents"
    };

    /** True when the target is a standard main-storage media directory. */
    static boolean isAllowedTargetDir(String absPath) {
        String rel = stripPrimaryStorage(absPath);
        if (rel == null || rel.isEmpty()) {
            return false;
        }
        String top = rel;
        int slash = top.indexOf('/');
        if (slash >= 0) {
            top = top.substring(0, slash);
        }
        for (String allowed : ALLOWED_MEDIA_DIRS) {
            if (allowed.equalsIgnoreCase(top)) {
                return true;
            }
        }
        return false;
    }

    /** Same-volume check - MediaStore cannot move across volumes. */
    static boolean isSameVolume(String srcPath, String targetDir) {
        String a = volumeRootOf(srcPath);
        String b = volumeRootOf(targetDir);
        return a != null && a.equals(b);
    }

    private static String volumeRootOf(String absPath) {
        String p = canonicalPrimaryPath(normalizeDirPath(absPath));
        if (p.isEmpty()) {
            return null;
        }
        String primary = "/storage/emulated/0";
        if (p.equals(primary) || p.startsWith(primary + "/")) {
            return primary;
        }
        if (p.startsWith("/storage/")) {
            String rest = p.substring("/storage/".length());
            int slash = rest.indexOf('/');
            String vol = (slash < 0) ? rest : rest.substring(0, slash);
            return "/storage/" + vol;
        }
        return null;
    }

    // native callbacks registered by Rust via register_native_methods

    /**
     * Called after the user picks a directory (either SAF or dialog).
     * Rust registers the native implementation at startup.
     */
    public static native void onDirectoryPicked(String path, boolean isInclude);

    /** Called after the user picks a move destination folder (empty string = cancelled). */
    public static native void onMoveTargetPicked(String path);

    /** Called with the encoded move outcome (see finishBatch). */
    public static native void onMoveFinished(String resultPayload);
}
