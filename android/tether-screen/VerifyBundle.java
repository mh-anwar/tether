// SPDX-License-Identifier: GPL-3.0-or-later
import java.io.OutputStream;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.security.cert.X509Certificate;
import java.security.interfaces.RSAPublicKey;
import java.util.HashSet;
import java.util.HexFormat;
import java.util.jar.JarFile;
import javax.naming.ldap.LdapName;

/** A successful jarsigner exit alone can mean an unsigned or partially signed bundle. */
class VerifyBundle {
    public static void main(String[] args) throws Exception {
        var expected = System.getenv("TETHER_PLAY_CERT_SHA256");
        if (expected == null || !expected.replace(":", "").matches("(?i)[a-f0-9]{64}")) {
            throw new IllegalArgumentException("Set TETHER_PLAY_CERT_SHA256 to the upload certificate fingerprint");
        }
        var seen = new HashSet<String>();
        try (var jar = new JarFile(Path.of(args[0]).toFile(), true)) {
            var entries = jar.entries();
            while (entries.hasMoreElements()) {
                var entry = entries.nextElement();
                var name = entry.getName();
                if (!seen.add(name)) throw new SecurityException("Duplicate bundle entry");
                if (entry.isDirectory() || name.matches("(?i)META-INF/(MANIFEST[.]MF|[^/]+[.](SF|RSA|DSA|EC))")) continue;
                // JarFile checks the entry digest when the last byte has been read.
                try (var stream = jar.getInputStream(entry)) {
                    stream.transferTo(OutputStream.nullOutputStream());
                }
                var signers = entry.getCodeSigners();
                if (signers == null || signers.length != 1) throw new SecurityException("Expected one signer per entry");
                var cert = (X509Certificate) signers[0].getSignerCertPath().getCertificates().get(0);
                var digest = MessageDigest.getInstance("SHA-256").digest(cert.getEncoded());
                if (!HexFormat.of().formatHex(digest).equalsIgnoreCase(expected.replace(":", ""))) {
                    throw new SecurityException("Unexpected Play upload certificate");
                }
                cert.checkValidity();
                if (!(cert.getPublicKey() instanceof RSAPublicKey rsa) || rsa.getModulus().bitLength() < 2048) {
                    throw new SecurityException("Play requires an RSA upload key of at least 2048 bits");
                }
                for (var rdn : new LdapName(cert.getSubjectX500Principal().getName()).getRdns()) {
                    if ("CN".equalsIgnoreCase(rdn.getType()) && "Android Debug".equalsIgnoreCase(rdn.getValue().toString())) {
                        throw new SecurityException("Refusing an Android debug certificate");
                    }
                }
            }
        }
        if (!seen.contains("base/manifest/AndroidManifest.xml")) throw new SecurityException("No base manifest");
        System.out.println("Play bundle signed with the expected upload certificate");
    }
}
