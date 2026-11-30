package main

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestNewerVersion(t *testing.T) {
	cases := []struct {
		latest, current string
		want            bool
	}{
		{"v0.5.9", "0.5.8", true},
		{"v0.5.9", "v0.5.9", false},
		{"v0.5.10", "v0.5.9", true},
		{"v0.6.0", "v0.5.99", true},
		{"v1.0.0", "v0.9.9", true},
		{"v0.5.8", "v0.5.9", false},
		{"v0.5.9", "v0.5.9-3-gabc123", false}, // local build on top of the tag
		{"v0.5.9", "dev", true},
		{"garbage", "v0.5.9", false},
		{"", "v0.5.9", false},
	}
	for _, c := range cases {
		if got := newerVersion(c.latest, c.current); got != c.want {
			t.Errorf("newerVersion(%q, %q) = %v, want %v", c.latest, c.current, got, c.want)
		}
	}
}

func TestAssetSelection(t *testing.T) {
	if got := assetName("darwin", "arm64"); got != "sup_darwin_arm64.tar.gz" {
		t.Fatalf("assetName = %q", got)
	}
	r := release{Tag: "v1.0.0", Assets: []releaseAsset{{Name: "sup_linux_amd64.tar.gz"}, {Name: "checksums.txt"}}}
	if _, ok := r.asset(assetName("linux", "amd64")); !ok {
		t.Fatal("linux/amd64 asset not found")
	}
	_, err := downloadRelease(http.DefaultClient, r, "windows", "amd64")
	if !errors.Is(err, errNoAsset) {
		t.Fatalf("want errNoAsset, got %v", err)
	}
}

func TestReplaceBinary(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "sup")
	if err := os.WriteFile(path, []byte("old"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := replaceBinary(path, []byte("new")); err != nil {
		t.Fatal(err)
	}
	got, _ := os.ReadFile(path)
	if string(got) != "new" {
		t.Fatalf("content = %q", got)
	}
	if fi, _ := os.Stat(path); fi.Mode().Perm() != 0755 {
		t.Fatalf("mode = %v", fi.Mode())
	}
	if entries, _ := os.ReadDir(dir); len(entries) != 1 {
		t.Fatalf("temp file left behind: %v", entries)
	}

	ro := t.TempDir()
	os.Chmod(ro, 0555)
	t.Cleanup(func() { os.Chmod(ro, 0755) })
	if err := replaceBinary(filepath.Join(ro, "sup"), []byte("x")); err == nil {
		t.Fatal("want an error in a read-only dir")
	}
}

func TestUpdateCheckThrottle(t *testing.T) {
	path := filepath.Join(t.TempDir(), "update-check.json")
	calls := 0
	fetch := func() (string, error) { calls++; return "v9.9.9", nil }
	now := time.Now()

	if got := latestKnownRelease(path, now, fetch); got != "v9.9.9" || calls != 1 {
		t.Fatalf("first check: %q, %d calls", got, calls)
	}
	if got := latestKnownRelease(path, now.Add(23*time.Hour), fetch); got != "v9.9.9" || calls != 1 {
		t.Fatalf("within 24h: %q, %d calls", got, calls)
	}
	if latestKnownRelease(path, now.Add(25*time.Hour), fetch); calls != 2 {
		t.Fatalf("after 24h: %d calls", calls)
	}

	// A failed check also waits a day before retrying.
	path2 := filepath.Join(t.TempDir(), "update-check.json")
	fails := 0
	fail := func() (string, error) { fails++; return "", errors.New("offline") }
	latestKnownRelease(path2, now, fail)
	latestKnownRelease(path2, now.Add(time.Hour), fail)
	if fails != 1 {
		t.Fatalf("failed check retried %d times", fails)
	}
}

func tarGz(t *testing.T, name string, body []byte) []byte {
	var buf bytes.Buffer
	gz := gzip.NewWriter(&buf)
	tw := tar.NewWriter(gz)
	tw.WriteHeader(&tar.Header{Name: name, Mode: 0755, Size: int64(len(body)), Typeflag: tar.TypeReg})
	tw.Write(body)
	tw.Close()
	gz.Close()
	return buf.Bytes()
}

func TestDownloadReleaseVerifiesChecksum(t *testing.T) {
	archive := tarGz(t, "sup", []byte("binary"))
	sum := sha256.Sum256(archive)
	name := assetName("linux", "arm64")
	sums := hex.EncodeToString(sum[:]) + "  " + name + "\n"

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case strings.HasSuffix(r.URL.Path, "/releases/latest"):
			fmt.Fprintf(w, `{"tag_name":"v1.2.3","assets":[{"name":%q,"browser_download_url":%q},{"name":"checksums.txt","browser_download_url":%q}]}`,
				name, "http://"+r.Host+"/a", "http://"+r.Host+"/sums")
		case r.URL.Path == "/a":
			w.Write(archive)
		case r.URL.Path == "/sums":
			w.Write([]byte(sums))
		}
	}))
	defer srv.Close()
	old := githubAPI
	githubAPI = srv.URL
	t.Cleanup(func() { githubAPI = old })

	r, err := fetchLatestRelease(srv.Client())
	if err != nil || r.Tag != "v1.2.3" {
		t.Fatalf("fetch: %+v %v", r, err)
	}
	bin, err := downloadRelease(srv.Client(), r, "linux", "arm64")
	if err != nil || string(bin) != "binary" {
		t.Fatalf("download: %q %v", bin, err)
	}

	sums = strings.Repeat("0", 64) + "  " + name + "\n"
	if _, err := downloadRelease(srv.Client(), r, "linux", "arm64"); err == nil || !strings.Contains(err.Error(), "checksum mismatch") {
		t.Fatalf("want checksum mismatch, got %v", err)
	}
}
