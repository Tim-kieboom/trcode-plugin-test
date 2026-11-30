package fx

import "testing"

func TestAdd(t *testing.T) {
	if Add(1, 2) != 3 {
		t.Fatal("1 + 2 is not 3")
	}
}

func TestFails(t *testing.T) {
	t.Errorf("got %d, want %d", Add(1, 1), 3)
}

func TestSkipped(t *testing.T) {
	t.Skip("not today")
}

func TestSub(t *testing.T) {
	t.Run("good", func(t *testing.T) {})
	t.Run("bad", func(t *testing.T) {
		t.Error("the subtest broke")
	})
}

func TestPanics(t *testing.T) {
	var numbers []int
	_ = numbers[2]
}

func BenchmarkAdd(b *testing.B) {
	for range b.N {
		Add(1, 2)
	}
}
