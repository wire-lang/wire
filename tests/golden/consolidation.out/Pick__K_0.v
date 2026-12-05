`timescale 1ns / 1ns
module Pick__K_0 (
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [7:0] a,
    /* verilator lint_on UNUSEDSIGNAL */
    output wire [3:0] y
);
    wire [3:0] _t2 = a[3:0];
    wire [3:0] _t1 = _t2;
    assign y = _t1;
endmodule
