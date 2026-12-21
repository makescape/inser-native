package lab.inser.companion.core;

import java.util.Locale;

/**
 * Clés des libellés. Chaque constante correspond à une ressource {@code R.string.<nom en
 * minuscules>} en anglais ({@code values/}) et en français ({@code values-fr/}), ce que vérifie
 * {@code mobile/android/tests/android.test.ts}. Les arguments sont tous des {@code %n$s}.
 */
public enum Msg {
    TITLE_START,
    TITLE_HOSTS,
    TITLE_RESTORING,
    START_UNPAIRED_TITLE,
    START_UNPAIRED_BODY,
    SECTION_TRIAL,
    TRIAL_BODY,
    TRIAL_PHONE_TITLE,
    TRIAL_TABLET_TITLE,
    TRIAL_REVOKED_TITLE,
    TRIAL_EXPIRED_TITLE,
    TRIAL_OTHER_TITLE,
    TRIAL_SUBTITLE,
    TRIAL_BANNER,
    HOST_CHECKING,
    HOST_SUBTITLE,
    RIGHTS_DECIDE,
    RIGHTS_READ,
    RIGHTS_SESSIONS,
    RIGHTS_NONE,
    SESSION_SUBTITLE,
    SESSION_REQUESTS,
    STATE_WAITING,
    STATE_IDLE,
    STATE_OTHER,
    SESSIONS_EMPTY,
    THREAD_SUBTITLE,
    THREAD_PARTIAL,
    THREAD_EMPTY,
    EV_TURN,
    EV_MESSAGE,
    EV_REQUEST_OPENED,
    EV_REQUEST_REVISED,
    EV_REQUEST_RESOLVED,
    EV_REQUEST_EXPIRED,
    EV_OTHER,
    EV_META,
    SECTION_EVENTS,
    SECTION_REQUESTS,
    REQUEST_TITLE,
    REQUEST_LATER,
    REQUEST_READ_ONLY,
    REQUESTS_NONE,
    DETAIL_PLACEHOLDER,
    LOADING,
    RESTORING,
    RESTORE_LOST,
    ERR_NOT_PAIRED,
    ERR_REVOKED,
    ERR_GRANT_EXPIRED,
    ERR_NOT_FOUND,
    ERR_INCOMPATIBLE,
    ERR_CAPABILITY,
    ERR_INVALID,
    ERR_UNKNOWN,
    ERR_UNAVAILABLE,
    ERR_HISTORY,
    ERR_CONTRACT_ASSET,
    ACTION_START_TRIAL,
    ACTION_OPEN_HOST,
    ACTION_OPEN_SESSION;

    /** Nom de la ressource Android correspondante. */
    public String res() {
        return name().toLowerCase(Locale.ROOT);
    }
}
