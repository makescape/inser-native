package lab.inser.companion.core;

/**
 * Un texte à afficher : soit une donnée projetée par l'hôte (rendue telle quelle), soit un libellé
 * {@link Msg} et ses arguments (texte brut ou autre {@link Text}). La couche Android le résout avec
 * les ressources de la langue courante.
 */
public final class Text {
    public final Msg msg;
    public final Object[] args;
    public final String raw;

    private Text(Msg msg, Object[] args, String raw) {
        this.msg = msg;
        this.args = args;
        this.raw = raw;
    }

    public static Text of(Msg msg, Object... args) {
        Object[] a = new Object[args.length];
        for (int k = 0; k < args.length; k++) {
            Object v = args[k];
            a[k] = v instanceof Text ? v : String.valueOf(v);
        }
        return new Text(msg, a, null);
    }

    public static Text raw(String value) {
        return new Text(null, new Object[0], value == null ? "" : value);
    }

    /** Forme stable, indépendante de la langue, pour les tests et les preuves expurgées. */
    @Override
    public String toString() {
        if (msg == null) {
            return raw;
        }
        StringBuilder b = new StringBuilder(msg.res()).append('(');
        for (int k = 0; k < args.length; k++) {
            if (k > 0) {
                b.append(", ");
            }
            b.append(args[k]);
        }
        return b.append(')').toString();
    }
}
