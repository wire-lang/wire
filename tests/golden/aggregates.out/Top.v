`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [11:0] p,
    input wire [11:0] raw,
    input wire [7:0] code,
    input wire valid,
    output wire [5:0] gray,
    output wire [11:0] swapped,
    output wire [11:0] decoded,
    output wire same,
    output wire [12:0] \tagged ,
    output wire [7:0] cmd,
    output wire [3:0] count
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [11:0] acc;
    initial acc = 12'd0;
    wire [3:0] r = p[11:8];
    wire [3:0] g = p[7:4];
    wire [3:0] b = p[3:0];
    wire [11:0] swapped_t0 = {{b, g}, r};
    wire [3:0] cmd_t0 = code[7:4];
    wire [3:0] count_t0 = acc[11:8];
    always @(posedge clk) begin
        if (rst) begin
            acc <= 12'd0;
        end else begin
            acc <= valid ? {count_t0 + 4'd1, acc[7:0]} : acc;
        end
    end
    assign gray = {1'b0, {1'b0, r} + {1'b0, g}} + {2'd0, b};
    assign swapped = swapped_t0;
    assign decoded = raw;
    assign same = raw == p;
    assign \tagged = {swapped_t0, valid};
    assign cmd = {{1'b0, cmd_t0} < 5'ha ? cmd_t0 : {4{1'bx}}, code[3:0]};
    assign count = count_t0;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
