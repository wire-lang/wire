`timescale 1ns / 1ns
module Step__F_2up__LIMIT_12 (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    output wire [7:0] y
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [7:0] r;
    initial r = 8'd1;
    wire [7:0] _t1 = r;
    wire [7:0] _t3 = 8'd12;
    wire _t4 = _t3 <= r;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [15:0] _t5 = 16'd780;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t6 = _t5[15:8];
    wire [7:0] _t7 = r + _t6;
    wire [7:0] _t8 = _t4 ? x : _t7;
    always @(posedge clk) begin
        if (rst) begin
            r <= 8'd1;
        end else begin
            r <= _t8;
        end
    end
    assign y = _t1;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
