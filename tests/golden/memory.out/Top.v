`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire we,
    input wire [2:0] wa,
    input wire [7:0] wd,
    input wire [2:0] ra,
    input wire [2:0] sel,
    output wire [7:0] square,
    output wire [7:0] old,
    output wire [7:0] latest,
    output wire [7:0] glyph,
    output wire [3:0] count,
    output wire [7:0] picked
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [7:0] squares [0:7];
    initial begin
        squares[0] = 8'd0;
        squares[1] = 8'd1;
        squares[2] = 8'd4;
        squares[3] = 8'd9;
        squares[4] = 8'h10;
        squares[5] = 8'h19;
        squares[6] = 8'h24;
        squares[7] = 8'h31;
    end
    reg [7:0] ram [0:7];
    initial begin
        ram[0] = 8'd0;
        ram[1] = 8'd0;
        ram[2] = 8'd0;
        ram[3] = 8'd0;
        ram[4] = 8'd0;
        ram[5] = 8'd0;
        ram[6] = 8'd0;
        ram[7] = 8'd0;
    end
    reg [7:0] shadow [0:7];
    reg [7:0] font [0:3];
    initial begin
        font[0] = 8'h3c;
        font[1] = 8'h42;
        font[2] = 8'h7e;
        font[3] = 8'h42;
    end
    reg [7:0] ram_rdata;
    reg [2:0] shadow_raddr;
    reg [3:0] n;
    initial n = 4'd0;
    wire [7:0] square_t0 = squares[ra];
    wire [7:0] shadow_rdata = shadow[shadow_raddr];
    wire [2:0] ram_t0 = n[2:0];
    wire ram_t1 = we ? 1'b1 : 1'b0;
    always @(posedge clk) begin
        if (rst) begin
            n <= 4'd0;
        end else begin
            n <= n + 4'd1;
        end
    end
    always @(posedge clk) begin
        if (ram_t1) ram[wa] <= wd;
        if (we ? 1'b0 : 1'b1) ram[ram_t0] <= squares[ram_t0];
        ram_rdata <= ram[ra];
    end
    always @(posedge clk) begin
        if (ram_t1) shadow[wa] <= wd;
        shadow_raddr <= ra;
    end
    assign square = square_t0;
    assign old = ram_rdata;
    assign latest = shadow_rdata;
    assign glyph = font[n[1:0]];
    assign count = n;
    assign picked = sel == 3'd0 ? square_t0 : sel < 3'd3 ? ram_rdata : we ? shadow_rdata : 8'd0;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
