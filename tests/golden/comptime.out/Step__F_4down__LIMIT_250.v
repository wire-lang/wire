// Step::<down, 250>  (comptime.wire)
`timescale 1ns / 1ns
module Step__F_4down__LIMIT_250 (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    output wire [7:0] y
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [7:0] r;
    initial r = 8'd1;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [15:0] r_t0 = 16'h30c;
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge clk) begin
        if (rst) begin
            r <= 8'd1;
        end else begin
            r <= 8'hfa <= r ? x : r - r_t0[15:8];
        end
    end
    assign y = r;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
