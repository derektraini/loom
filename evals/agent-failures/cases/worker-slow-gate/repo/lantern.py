"""Print the lamps on each street, then the total."""
STREETS = {"Ash Lane": 4, "Birch Row": 7, "Cedar Way": 5}


def main():
    for street, lamps in STREETS.items():
        print(f"{street}: {lamps}")
    print(f"total: {sum(STREETS.values())}")


if __name__ == "__main__":
    main()
