package inner

import "testing"

// The same name as a test of the package above.
func TestAdd(t *testing.T) {
	if Double(2) != 4 {
		t.Fatal("double 2 is not 4")
	}
}
