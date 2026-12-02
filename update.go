package main

import (
	"archive/tar"
	"bufio"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"go/build"
	"io"
	"io/fs"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"strconv"
	"strings"
	"time"

	tea "github.com/charmbracelet/bubbletea"
)

// version is stamped by goreleaser and the Makefile via -ldflags "-X main.version=...".
var version = "dev"

const (
	releaseRepo         = "superultrainc/sup"
	updateCheckInterval = 24 * time.Hour
)

// currentVersion falls back to the module version so `go install ...@vX` builds know theirs.
func currentVersion() string {
	if version != "dev" {
		return version
	}
	if bi, ok := debug.ReadBuildInfo(); ok && bi.Main.Version != "" && bi.Main.Version != "(devel)" {
		return bi.Main.Version
	}
	return version
}

// parseVersion reads "v1.2.3" (prerelease/build suffixes ignored).
func parseVersion(s string) ([3]int, bool) {
	var v [3]int
	s = strings.TrimPrefix(strings.TrimSpace(s), "v")
	if i := strings.IndexAny(s, "-+"); i >= 0 {
		s = s[:i]
	}
	parts := strings.Split(s, ".")
	if len(parts) != 3 {
		return v, false
	}
	for i, p := range parts {
		n, err := strconv.Atoi(p)
		if err != nil || n < 0 {
			return v, false
		}
		v[i] = n
	}
	return v, true
}

// newerVersion reports whether latest is a higher release than current.
// An unparseable current (a dev build) counts as older.
func newerVersion(latest, current string) bool {
	l, ok := parseVersion(latest)
	if !ok {
		return false
	}
	c, ok := parseVersion(current)
	if !ok {
		return true
	}
	for i := range l {
		if l[i] != c[i] {
			return l[i] > c[i]
		}
	}
	return false
}

// assetName matches the archive names in .goreleaser.yml.
func assetName(goos, goarch string) string {
	return fmt.Sprintf("sup_%s_%s.tar.gz", goos, goarch)
}

type releaseAsset struct {
	Name string `json:"name"`
	URL  string `json:"browser_download_url"`
}

type release struct {
	Tag    string         `json:"tag_name"`
	Assets []releaseAsset `json:"assets"`
}

func (r release) asset(name string) (releaseAsset, bool) {
	for _, a := range r.Assets {
		if a.Name == name {
			return a, true
		}
	}
	return releaseAsset{}, false
}

// fetchLatestRelease uses the gh token when there is one, else goes unauthenticated.
func fetchLatestRelease(client *http.Client) (release, error) {
	get := func(auth bool) (*http.Response, error) {
		req, err := http.NewRequest("GET", githubAPI+"/repos/"+releaseRepo+"/releases/latest", nil)
		if err != nil {
			return nil, err
		}
		req.Header.Set("Accept", "application/vnd.github+json")
		if auth {
			req.Header.Set("Authorization", "Bearer "+ghToken)
		}
		return client.Do(req)
	}
	resp, err := get(ghToken != "")
	if err == nil && resp.StatusCode == 401 && ghToken != "" {
		resp.Body.Close()
		resp, err = get(false)
	}
	if err != nil {
		return release{}, err
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	if err != nil {
		return release{}, err
	}
	if resp.StatusCode != 200 {
		return release{}, apiError(resp.StatusCode, data)
	}
	var r release
	if err := json.Unmarshal(data, &r); err != nil {
		return release{}, err
	}
	if r.Tag == "" {
		return release{}, errors.New("latest release has no tag")
	}
	return r, nil
}

func download(client *http.Client, url string) ([]byte, error) {
	resp, err := client.Get(url)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return nil, fmt.Errorf("download %s: HTTP %d", url, resp.StatusCode)
	}
	return io.ReadAll(io.LimitReader(resp.Body, 200<<20))
}

// checksumFor finds name's sha256 in a goreleaser checksums.txt.
func checksumFor(sums []byte, name string) (string, bool) {
	sc := bufio.NewScanner(bytes.NewReader(sums))
	for sc.Scan() {
		f := strings.Fields(sc.Text())
		if len(f) == 2 && f[1] == name {
			return strings.ToLower(f[0]), true
		}
	}
	return "", false
}

// extractBinary pulls the `sup` file out of a release tar.gz.
func extractBinary(archive []byte) ([]byte, error) {
	gz, err := gzip.NewReader(bytes.NewReader(archive))
	if err != nil {
		return nil, err
	}
	tr := tar.NewReader(gz)
	for {
		h, err := tr.Next()
		if err == io.EOF {
			return nil, errors.New("archive has no sup binary")
		}
		if err != nil {
			return nil, err
		}
		if h.Typeflag == tar.TypeReg && filepath.Base(h.Name) == "sup" {
			return io.ReadAll(io.LimitReader(tr, 200<<20))
		}
	}
}

var errNoAsset = errors.New("no release asset for this platform")

// downloadRelease fetches this platform's archive, checks it against checksums.txt and returns the binary.
func downloadRelease(client *http.Client, r release, goos, goarch string) ([]byte, error) {
	name := assetName(goos, goarch)
	a, ok := r.asset(name)
	if !ok {
		return nil, fmt.Errorf("%w (%s/%s): %s has no %s", errNoAsset, goos, goarch, r.Tag, name)
	}
	sumsAsset, ok := r.asset("checksums.txt")
	if !ok {
		return nil, fmt.Errorf("%s has no checksums.txt; refusing an unverified download", r.Tag)
	}
	sums, err := download(client, sumsAsset.URL)
	if err != nil {
		return nil, err
	}
	want, ok := checksumFor(sums, name)
	if !ok {
		return nil, fmt.Errorf("checksums.txt has no entry for %s", name)
	}
	archive, err := download(client, a.URL)
	if err != nil {
		return nil, err
	}
	got := sha256.Sum256(archive)
	if hex.EncodeToString(got[:]) != want {
		return nil, fmt.Errorf("checksum mismatch for %s", name)
	}
	return extractBinary(archive)
}

// replaceBinary swaps path for bin atomically: temp file in the same dir, then rename.
func replaceBinary(path string, bin []byte) error {
	dir := filepath.Dir(path)
	f, err := os.CreateTemp(dir, ".sup-update-*")
	if err != nil {
		return err
	}
	tmp := f.Name()
	defer os.Remove(tmp) // no-op after a successful rename
	if _, err := f.Write(bin); err != nil {
		f.Close()
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	if err := os.Chmod(tmp, 0755); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

// goInstallDir is where `go install` puts binaries.
func goInstallDir() string {
	if gobin := os.Getenv("GOBIN"); gobin != "" {
		return gobin
	}
	gopath := os.Getenv("GOPATH")
	if gopath == "" {
		gopath = build.Default.GOPATH
	}
	return filepath.Join(filepath.SplitList(gopath)[0], "bin")
}

func samePath(a, b string) bool {
	if ra, err := filepath.EvalSymlinks(a); err == nil {
		a = ra
	}
	if rb, err := filepath.EvalSymlinks(b); err == nil {
		b = rb
	}
	return filepath.Clean(a) == filepath.Clean(b)
}

// runUpdate is `sup update`.
func runUpdate() error {
	_ = loadGHToken() // optional; only raises the rate limit
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	if exe, err = filepath.EvalSymlinks(exe); err != nil {
		return err
	}
	if samePath(filepath.Dir(exe), goInstallDir()) {
		return fmt.Errorf("sup was installed with `go install`; update it with:\n  go install github.com/%s@latest", releaseRepo)
	}

	client := &http.Client{Timeout: 2 * time.Minute}
	cur := currentVersion()
	r, err := fetchLatestRelease(client)
	if err != nil {
		return fmt.Errorf("checking the latest release: %w", err)
	}
	saveUpdateCheck(updateCheckPath(), updateCheck{Checked: time.Now(), Latest: r.Tag})
	if !newerVersion(r.Tag, cur) {
		fmt.Printf("sup %s is already the latest version.\n", cur)
		return nil
	}

	// Fail on permissions before downloading anything.
	if probe, err := os.CreateTemp(filepath.Dir(exe), ".sup-update-*"); err != nil {
		if errors.Is(err, fs.ErrPermission) {
			return fmt.Errorf("no write permission to %s.\nReinstall to ~/.local/bin (no sudo needed):\n  curl -sSL https://raw.githubusercontent.com/%s/main/install.sh | bash", filepath.Dir(exe), releaseRepo)
		}
		return err
	} else {
		probe.Close()
		os.Remove(probe.Name())
	}

	fmt.Printf("Updating sup %s → %s...\n", cur, r.Tag)
	bin, err := downloadRelease(client, r, runtime.GOOS, runtime.GOARCH)
	if err != nil {
		return err
	}
	if err := replaceBinary(exe, bin); err != nil {
		return fmt.Errorf("replacing %s: %w", exe, err)
	}
	fmt.Printf("Updated %s to %s.\n", exe, r.Tag)
	return nil
}

// Startup check: at most one API call per day, off the UI goroutine.

type updateCheck struct {
	Checked time.Time `json:"checked"`
	Latest  string    `json:"latest"`
}

type updateAvailableMsg struct{ tag string }

func updateCheckPath() string { return filepath.Join(cacheDir(), "update-check.json") }

func loadUpdateCheck(path string) (updateCheck, bool) {
	data, err := os.ReadFile(path)
	if err != nil {
		return updateCheck{}, false
	}
	var c updateCheck
	return c, json.Unmarshal(data, &c) == nil
}

func saveUpdateCheck(path string, c updateCheck) {
	if data, err := json.Marshal(c); err == nil {
		_ = os.WriteFile(path, data, 0644)
	}
}

// latestKnownRelease returns the cached tag while it is under a day old, else asks GitHub.
func latestKnownRelease(path string, now time.Time, fetch func() (string, error)) string {
	if c, ok := loadUpdateCheck(path); ok && now.Sub(c.Checked) < updateCheckInterval && now.After(c.Checked) {
		return c.Latest
	}
	tag, err := fetch()
	// Record failures too, so being offline doesn't mean a request every launch.
	saveUpdateCheck(path, updateCheck{Checked: now, Latest: tag})
	if err != nil {
		return ""
	}
	return tag
}

// checkForUpdateCmd hints at a newer release; it never installs anything.
func checkForUpdateCmd() tea.Msg {
	cur := currentVersion()
	if demoMode || os.Getenv("SUP_NO_UPDATE_CHECK") == "1" || cur == "dev" {
		return nil
	}
	tag := latestKnownRelease(updateCheckPath(), time.Now(), func() (string, error) {
		r, err := fetchLatestRelease(&http.Client{Timeout: 10 * time.Second})
		return r.Tag, err
	})
	if !newerVersion(tag, cur) {
		return nil
	}
	return updateAvailableMsg{tag}
}
